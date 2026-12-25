//! A review desk's magnitudes follow their inputs: whenever what the current
//! event's magnitudes read changes, they are measured again by themselves.
//! There is no command for it.
//!
//! The inputs, and what notices a change of each:
//! - the origin: a location measures the magnitudes in its own pass
//!   ([`Actor::on_analysis_done`]); undo, redo, an event opened, added or
//!   made current change it as any other change of the workspace does
//!   (read from the session after every batch of messages,
//!   [`Actor::follow_magnitude_inputs`]);
//! - the picks (Mpd reads the P picks; a distant station's teleseismic span
//!   starts at its P): read from the session the same way;
//! - the responses of the scope's stations: [`crate::EngineCommand::RefreshResponses`]
//!   (a response file dropped on the desk, kept for now or saved, an FDSN
//!   response cached, an epoch deleted) and what the other engines learned
//!   ([`Actor::refill_offline_stations`]);
//! - the data of the scope: a history fetch over the data held and files
//!   added to it. 加入全球測站 measures the magnitudes itself once its
//!   stations join, and the spans a waiting magnitude job fetches for itself
//!   ([`super::desk_spans`]) are part of that job, not a change.
//!
//! The desk has no magnitude settings: every run uses
//! [`qn_magnitude::MagnitudeConfig::default`].
//!
//! The run is the desk's magnitude job ([`Actor::compute_magnitudes`]): it
//! waits for the scope's data and teleseismic spans and measures, shown as
//! [`crate::event::EventView::measuring`]. It locks nothing: picks, undo and
//! redo, switching events and 重新定位 stay available while it runs. It
//! starts once no job waits or runs and the inputs have stayed unchanged for
//! [`crate::EngineConfig::magnitude_settle`], or, while the origin is stale
//! and the picks allow a location,
//! [`crate::EngineConfig::magnitude_relocate_settle`]: the desk relocates by
//! itself then, and the location's own magnitudes take the run's place.
//!
//! The run reads a snapshot of its inputs ([`Snapshot`]: the current
//! event's [`Inputs`] and the generation of the scope's responses and data).
//! Its result is applied only when they still hold, before its job starts
//! and when it ends; otherwise it is dropped and the run is due again, with
//! the latest state. Switching events drops it at once. A job that needs
//! the lock (a location, auto-pick, 加入全球測站, the distant stations'
//! picking) supersedes it ([`Actor::supersede_magnitudes`]): the run is
//! dropped and due again, and a location or auto-pick that measures the
//! magnitudes takes it.
//!
//! Changes coalesce: however many come before a run reads its inputs, or
//! while it runs, they make one run more, with the latest state. A change
//! while the current event has no origin does nothing, and cancelling a job
//! drops what was due until the next change.
//!
//! A fresh event's W-phase Mww is measured again once, when the records of
//! its farther stations exist ([`super::wphase_job`]): its time on the data
//! clock makes the run due, as a change does.
//!
//! A streaming engine does not follow: its events come from the monitor,
//! whose real-time pipeline measures their magnitudes.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use qn_core::{Epoch, Nslc, Phase, Station};

use crate::event::MessageView;

use super::Actor;
use super::stations_meta::station_codes;

/// What a run reads of the current event, and whether one is due.
#[derive(Default)]
pub(super) struct MagnitudeDue {
    /// When the latest change came, while a run is due.
    pub(super) since: Option<Instant>,
    /// The session revision [`Self::seen`] was read at.
    revision: Option<u64>,
    /// The current event's inputs as last read.
    seen: Inputs,
    /// Counts the changes of the scope's responses and data
    /// ([`Actor::magnitudes_changed`]).
    generation: u64,
    /// What the running magnitude run read.
    running: Option<Snapshot>,
    /// The W-phase rerun of an event: when its records for Mww exist
    /// ([`Actor::note_wphase_rerun`]).
    pub(super) wphase_rerun: Option<(String, Epoch)>,
    /// The last W-phase rerun made due: its event and time.
    pub(super) wphase_rerun_done: Option<(String, Epoch)>,
}

/// The current event as its magnitudes read it: which event, its
/// hypocentre and the model it was located in (the windows follow it), and
/// each pick's channel, phase and time (bit patterns, so a NaN compares
/// equal to itself).
#[derive(Clone, Debug, Default, PartialEq)]
struct Inputs {
    event: String,
    origin: Option<([u64; 4], String)>,
    picks: Vec<(Nslc, Phase, u64)>,
}

/// What a magnitude run read when it started: the current event's inputs
/// and the generation of the scope's responses and data.
#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    inputs: Inputs,
    generation: u64,
}

/// Whether the message shown when a run starts comes back when it succeeds
/// (as a location's note does): not when it is what the last run said
/// (`event.no_magnitude`, the channels without data) or a passing state
/// (`event.loading`, `event.busy`, `event.cancelled`).
pub(super) fn carries_over(message: &MessageView) -> bool {
    !matches!(
        message.key.as_str(),
        "event.no_magnitude" | "event.no_data" | "event.loading" | "event.busy" | "event.cancelled"
    )
}

impl Actor {
    /// After every batch of messages: notes a change of the current event's
    /// inputs, then starts the run that is due when it may
    /// ([`Self::run_due_magnitudes`]).
    pub(super) fn follow_magnitude_inputs(&mut self) {
        self.read_magnitude_inputs();
        let switched = self
            .magnitude_due
            .running
            .as_ref()
            .is_some_and(|run| run.inputs.event != self.session.current_id());
        if switched && self.session.measuring() {
            // Another event is current: the run is dropped at once.
            self.drop_measuring();
            self.emit_event();
        }
        self.run_due_magnitudes();
    }

    /// The scope's responses or data changed: a run is due when the current
    /// event has an origin.
    pub(super) fn magnitudes_changed(&mut self) {
        self.magnitude_due.generation = self.magnitude_due.generation.wrapping_add(1);
        if !self.cfg.offline {
            return;
        }
        self.read_magnitude_inputs();
        if self.session.workspace().current().origin.is_some() {
            self.magnitude_due.since = Some(Instant::now());
        }
    }

    /// How many times the scope's responses or data changed
    /// ([`Self::magnitudes_changed`]): the depth-phase step follows the
    /// data the same way ([`Self::follow_depth_phases`]).
    pub(super) fn data_generation(&self) -> u64 {
        self.magnitude_due.generation
    }

    /// A job reads the inputs now (a magnitude job, or a location that
    /// measures them): what was due is taken, and returned.
    pub(super) fn take_magnitude_due(&mut self) -> Option<Instant> {
        self.read_magnitude_inputs();
        self.magnitude_due.since.take()
    }

    /// A job measured the current event's magnitudes from what it is now
    /// (a location, or an auto-pick that relocated it): its own change is
    /// no reason to measure again. What became due while it ran stays.
    pub(super) fn magnitudes_measured(&mut self) {
        self.magnitude_due.revision = Some(self.session.revision());
        self.magnitude_due.seen = self.magnitude_inputs();
    }

    /// A location that took `due` ([`Self::take_magnitude_due`]) did not
    /// measure the magnitudes (it failed): they are due again.
    pub(super) fn restore_magnitude_due(&mut self, due: Option<Instant>) {
        if !self.cfg.offline {
            return;
        }
        self.magnitude_due.since = match (self.magnitude_due.since, due) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }

    /// The user cancelled a job: nothing is due until the next change.
    pub(super) fn forget_magnitude_due(&mut self) {
        self.magnitudes_measured();
        self.magnitude_due.since = None;
    }

    /// A magnitude run starts: it reads its inputs now (what was due is
    /// taken) and locks nothing while it waits and measures.
    pub(super) fn begin_measuring(&mut self) {
        self.take_magnitude_due();
        self.magnitude_due.running = Some(self.magnitude_snapshot());
        self.session.start_measuring();
    }

    /// Whether what the magnitude run read still holds. A job started
    /// without a run (none read anything) holds.
    pub(super) fn measured_inputs_hold(&self) -> bool {
        self.magnitude_due
            .running
            .as_ref()
            .is_none_or(|run| *run == self.magnitude_snapshot())
    }

    /// The magnitude run's result has come: whether what it read still
    /// holds, for the result to be applied. The run is over either way.
    pub(super) fn measured_result_holds(&mut self) -> bool {
        let holds = self.measured_inputs_hold();
        self.magnitude_due.running = None;
        holds
    }

    /// The magnitude run is dropped, waiting or measuring: its job is
    /// cancelled (its result, when it comes, is ignored) and its wait
    /// ends. Nothing becomes due.
    pub(super) fn drop_measuring(&mut self) {
        if !self.session.measuring() {
            return;
        }
        if let Some(job) = self.active.take() {
            job.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.magnitude_due.running = None;
        self.session.stop_running();
        self.end_magnitude_wait();
        self.reset_progress_gate();
    }

    /// A job that needs the lock starts: the magnitude run gives way
    /// ([`Self::drop_measuring`]) and is due again, for that job to take
    /// (a location measures the magnitudes in its own pass) or to run once
    /// it ends.
    pub(super) fn supersede_magnitudes(&mut self) {
        if !self.session.measuring() {
            return;
        }
        self.drop_measuring();
        self.restore_magnitude_due(Some(Instant::now()));
    }

    /// When the due run may start, if one is due and nothing runs: the main
    /// loop wakes then.
    pub(super) fn magnitude_wake(&self) -> Option<Instant> {
        if self.magnitude_job_blocked() {
            return None;
        }
        let settled = self
            .magnitude_due
            .since
            .map(|since| since + self.magnitude_settle());
        match (settled, self.wphase_rerun_wake()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The scope's stations, as the magnitudes read them (each one's
    /// `Debug` text: coordinates and channels with their responses, a NaN
    /// equal to itself). Compared before and after the stations are
    /// refilled.
    pub(super) fn scope_station_text(&self) -> Vec<String> {
        let scope: HashSet<(&str, &str)> =
            self.session.channels().iter().map(station_codes).collect();
        self.stations
            .iter()
            .filter(|s| scope.contains(&(&*s.id.net, &*s.id.sta)))
            .map(|s: &Station| format!("{s:?}"))
            .collect()
    }

    /// Reads the current event's inputs when the session changed since the
    /// last read: a change makes a run due when the event has an origin,
    /// and drops what was due when it has none (another event is current,
    /// or its location was undone).
    fn read_magnitude_inputs(&mut self) {
        if !self.cfg.offline {
            return;
        }
        let revision = self.session.revision();
        if self.magnitude_due.revision == Some(revision) {
            return;
        }
        self.magnitude_due.revision = Some(revision);
        let inputs = self.magnitude_inputs();
        if inputs == self.magnitude_due.seen {
            return;
        }
        let located = inputs.origin.is_some();
        self.magnitude_due.seen = inputs;
        self.magnitude_due.since = located.then(Instant::now);
    }

    fn magnitude_inputs(&self) -> Inputs {
        let ws = self.session.workspace();
        let current = ws.current();
        let mut picks: Vec<(Nslc, Phase, u64)> = ws
            .event_picks(&current.id)
            .map(|p| (p.pick.nslc.clone(), p.pick.phase, p.pick.time.to_bits()))
            .collect();
        picks.sort();
        Inputs {
            event: current.id.clone(),
            origin: current.origin.as_ref().map(|origin| {
                let h = origin.hypo;
                (
                    [h.time, h.lat, h.lon, h.depth_km].map(f64::to_bits),
                    origin.velocity_model.clone(),
                )
            }),
            picks,
        }
    }

    fn magnitude_snapshot(&self) -> Snapshot {
        Snapshot {
            inputs: self.magnitude_inputs(),
            generation: self.magnitude_due.generation,
        }
    }

    /// Whether a job waits or runs (or a chain of them is between steps).
    pub(super) fn magnitude_job_blocked(&self) -> bool {
        self.active.is_some()
            || self.session.is_busy()
            || self.session.autopick
            || self.session.magnitudes_waiting
            || self.far.is_some()
            || self.depth.state.is_some()
    }

    /// How long the inputs stay unchanged before the run: longer while the
    /// origin is stale and the picks allow a location, which the desk then
    /// runs by itself.
    fn magnitude_settle(&self) -> Duration {
        if self.session.workspace().current().origin_stale && self.session.locate_block().is_none()
        {
            self.cfg.magnitude_relocate_settle
        } else {
            self.cfg.magnitude_settle
        }
    }

    /// Starts the due run once nothing runs and the inputs have settled.
    /// Without an origin nothing is due any more.
    fn run_due_magnitudes(&mut self) {
        self.take_due_wphase_rerun();
        let Some(since) = self.magnitude_due.since else {
            return;
        };
        if self.magnitude_job_blocked() {
            return;
        }
        if self.session.workspace().current().origin.is_none() {
            self.magnitude_due.since = None;
            return;
        }
        if since.elapsed() < self.magnitude_settle() {
            return;
        }
        self.magnitude_due.since = None;
        self.compute_magnitudes();
    }
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::Receiver;
    use qn_core::{Epoch, Event, Origin, Trace};
    use qn_pipeline::magnitude::MagnitudeOutcome;

    use super::*;
    use crate::event::{AutoOutcome, AutoSummary, EditResult};
    use crate::service::EngineCommand;
    use crate::service::analysis::{ActiveJob, AnalysisJob, AnalysisResult, Located};
    use crate::service::global_stations::tests::{
        Listing, O, desk_holding, hypo, key, measuring, nacb, service, work,
    };
    use crate::service::jobs::Job;

    /// TW.NACB held over its whole teleseismic span.
    const LONG: (Epoch, Epoch) = (O - 600.0, O + 4000.0);
    /// TW.NACB held from ten minutes before the origin to nine after: the
    /// end of its teleseismic span is missing.
    const SHORT: (Epoch, Epoch) = (O - 600.0, O + 540.0);

    /// A review desk (no history service) holding TW.NACB with its P pick,
    /// located when `located`, measuring as soon as nothing runs.
    fn desk(located: bool) -> (Actor, Receiver<AnalysisJob>) {
        let (mut actor, _jobs, analysis, _events) = desk_holding(None, located, LONG);
        at_once(&mut actor);
        actor.follow_magnitude_inputs();
        drain(&analysis);
        finish_any(&mut actor);
        (actor, analysis)
    }

    fn at_once(actor: &mut Actor) {
        actor.cfg.magnitude_settle = Duration::ZERO;
        actor.cfg.magnitude_relocate_settle = Duration::ZERO;
    }

    /// The magnitude jobs started since the last look.
    fn started(analysis: &Receiver<AnalysisJob>) -> usize {
        analysis
            .try_iter()
            .filter(|job| matches!(job, AnalysisJob::Magnitudes(_)))
            .count()
    }

    fn drain(analysis: &Receiver<AnalysisJob>) {
        while analysis.try_recv().is_ok() {}
    }

    /// The running job ends with no magnitudes measured.
    fn finish(actor: &mut Actor) {
        let id = actor.active.as_ref().expect("a job runs").id();
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::default()));
    }

    fn finish_any(actor: &mut Actor) {
        if actor.active.is_some() {
            finish(actor);
        }
    }

    /// Job `id` ends with ML `value`.
    fn measured(actor: &mut Actor, id: u64, value: f64) {
        let outcome = MagnitudeOutcome {
            magnitudes: vec![qn_core::Magnitude {
                mag_type: qn_core::MagType::ML,
                value,
                uncertainty: 0.1,
                station_magnitudes: Vec::new(),
            }],
            ..MagnitudeOutcome::default()
        };
        actor.on_analysis_done(id, AnalysisResult::Magnitudes(Box::new(outcome)));
    }

    fn running(actor: &Actor) -> u64 {
        actor.active.as_ref().expect("a job runs").id()
    }

    /// The current event's magnitudes.
    fn values(actor: &Actor) -> Vec<f64> {
        actor
            .session
            .workspace()
            .current()
            .magnitudes
            .iter()
            .map(|m| m.value)
            .collect()
    }

    /// The current event's pick of `phase` at TW.NACB.
    fn nacb_pick(actor: &Actor, phase: qn_core::Phase) -> Option<(String, Epoch, u8)> {
        let ws = actor.session.workspace();
        ws.event_picks(ws.current_id())
            .find(|p| p.pick.nslc == nacb() && p.pick.phase == phase)
            .map(|p| (p.id.clone(), p.pick.time, p.pick.weight))
    }

    fn origin_at(lat: f64) -> Origin {
        Origin {
            hypo: qn_core::Hypocenter { lat, ..hypo() },
            velocity_model: "AK135".into(),
            ..Origin::default()
        }
    }

    /// Nothing changed: nothing runs, however often it looks.
    #[test]
    fn unchanged_inputs_run_nothing() {
        let (mut actor, analysis) = desk(true);
        for _ in 0..3 {
            actor.follow_magnitude_inputs();
        }
        assert_eq!(started(&analysis), 0);
        assert!(actor.magnitude_wake().is_none());
    }

    /// An origin set another way than by a location (here directly, as
    /// undo or opening an event would) runs the job once; it runs to its
    /// end, and nothing more follows.
    #[test]
    fn a_new_origin_measures_once() {
        let (mut actor, analysis) = desk(false);
        actor.session.set_origin(origin_at(44.0), Vec::new(), false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        assert_eq!(measuring(&actor).as_deref(), Some("magnitudes"));
        assert!(!actor.session.is_busy(), "it locks nothing");
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "one run");
        finish(&mut actor);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "its own result is no change");
        assert!(!actor.session.is_busy());
    }

    /// Several changes before it looks, of any kind, make one run.
    #[test]
    fn changes_before_a_run_coalesce() {
        let (mut actor, analysis) = desk(true);
        actor.session.set_origin(origin_at(44.1), Vec::new(), false);
        actor.magnitudes_changed();
        actor.refresh_responses(false);
        actor.session.set_origin(origin_at(44.2), Vec::new(), false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
    }

    /// Changes while a job runs make one run more after it, with the latest
    /// state; not one per change.
    #[test]
    fn changes_while_running_make_one_run_more() {
        let (mut actor, analysis) = desk(true);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        for _ in 0..3 {
            actor.refresh_responses(false);
            actor.follow_magnitude_inputs();
        }
        assert_eq!(started(&analysis), 0, "waits for the running job");
        let id = running(&actor);
        measured(&mut actor, id, 4.2);
        assert!(
            values(&actor).is_empty(),
            "read before the responses changed"
        );
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "one run more");
        finish(&mut actor);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
    }

    /// Without an origin no change starts anything, and switching to an
    /// event without one drops what was due.
    #[test]
    fn without_an_origin_nothing_runs() {
        let (mut actor, analysis) = desk(false);
        actor.refresh_responses(false);
        actor.magnitudes_changed();
        assert_eq!(
            actor.session.place(nacb(), qn_core::Phase::S, O + 600.0),
            EditResult::Applied
        );
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);

        let (mut actor, analysis) = desk(true);
        actor.cfg.magnitude_settle = Duration::from_secs(3600);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert!(actor.magnitude_due.since.is_some());
        actor.new_event();
        actor.follow_magnitude_inputs();
        assert!(actor.magnitude_due.since.is_none());
        assert!(actor.magnitude_wake().is_none());
        at_once(&mut actor);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
    }

    /// Making a located event current measures it; an event added from the
    /// monitor (as opening one does) too.
    #[test]
    fn switching_and_loading_events_measure_them() {
        let (mut actor, analysis) = desk(true);
        let located = actor.session.current_id().to_string();
        actor.new_event();
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "the new event has no origin");
        actor.select_event(&located);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        finish(&mut actor);

        let auto = Event {
            id: "qn-a".into(),
            origin: Some(origin_at(43.0)),
            ..Event::default()
        };
        assert!(actor.session.add_auto("qn-a", auto));
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
    }

    /// Undo and redo change the picks (and with them what Mpd reads): each
    /// measures again.
    #[test]
    fn undo_and_redo_measure_again() {
        let (mut actor, analysis) = desk(true);
        assert_eq!(
            actor.session.place(nacb(), qn_core::Phase::S, O + 600.0),
            EditResult::Applied
        );
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "the pick");
        finish(&mut actor);
        actor.on_command(EngineCommand::Undo);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "undo");
        finish(&mut actor);
        actor.on_command(EngineCommand::Redo);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "redo");
    }

    /// Picks enough for the desk to relocate the event.
    fn relocatable(actor: &mut Actor) {
        for (sta, phase, dt) in [
            ("SSLB", qn_core::Phase::P, 380.0),
            ("TPUB", qn_core::Phase::P, 390.0),
            ("TPUB", qn_core::Phase::S, 600.0),
        ] {
            let nslc = qn_core::Nslc::new("TW", sta, "", "BHZ");
            assert_eq!(
                actor.session.place(nslc, phase, O + dt),
                EditResult::Applied
            );
        }
    }

    /// A pick edit that lets the desk relocate waits past its automatic
    /// location; a location then measures the magnitudes itself.
    #[test]
    fn a_relocatable_pick_edit_waits_for_the_location() {
        let (mut actor, analysis) = desk(true);
        actor.cfg.magnitude_relocate_settle = Duration::from_secs(3600);
        relocatable(&mut actor);
        assert!(actor.session.workspace().current().origin_stale);
        assert!(actor.session.locate_block().is_none());
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "waits for the location");
        assert!(actor.magnitude_wake().is_some());
        // Not stale (or not locatable): the usual settle.
        actor.cfg.magnitude_relocate_settle = Duration::ZERO;
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
    }

    /// A location takes the run that was due: it measures the magnitudes
    /// in its own pass, and nothing runs after it. When it fails, the run
    /// is due again.
    #[test]
    fn a_location_takes_the_run_and_gives_it_back_when_it_fails() {
        for ok in [true, false] {
            let (mut actor, analysis) = desk(true);
            actor.cfg.magnitude_relocate_settle = Duration::from_secs(3600);
            relocatable(&mut actor);
            actor.follow_magnitude_inputs();
            assert!(actor.magnitude_due.since.is_some());
            actor.locate_from(String::new(), false, None, None);
            assert!(matches!(analysis.try_recv(), Ok(AnalysisJob::Locate(_))));
            assert!(actor.magnitude_due.since.is_none(), "taken");
            let id = actor.active.as_ref().expect("locating").id();
            let result = if ok {
                AnalysisResult::Locate(Ok(Located::for_test(origin_at(44.0))))
            } else {
                AnalysisResult::Locate(Err(MessageView::new("event.error").arg("text", "no")))
            };
            actor.on_analysis_done(id, result);
            at_once(&mut actor);
            actor.follow_magnitude_inputs();
            assert_eq!(started(&analysis), usize::from(!ok), "located: {ok}");
        }
    }

    /// The responses of the scope's stations changed: a dropped response
    /// file, kept for now or saved, or an FDSN response cached, all reach
    /// the engine as `RefreshResponses`.
    #[test]
    fn a_change_of_the_responses_measures_again() {
        let (mut actor, analysis) = desk(true);
        actor.on_command(EngineCommand::RefreshResponses {
            clear_missing: false,
        });
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
    }

    /// A history fetch over the data held merges into it: measured again.
    /// One apart from it starts over, without an origin: nothing.
    #[test]
    fn a_history_fetch_over_the_data_held_measures_again() {
        let (mut actor, analysis) = desk(true);
        let seq = actor.history_seq;
        let more = Trace::new(nacb(), LONG.1, 1.0, vec![1.0; 600]);
        actor.on_history_fetch(
            seq,
            LONG.1,
            LONG.1 + 600.0,
            Ok(vec![more]),
            Vec::new(),
            None,
        );
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        finish(&mut actor);

        let far = Trace::new(nacb(), O + 50_000.0, 1.0, vec![1.0; 60]);
        actor.on_history_fetch(
            seq,
            O + 50_000.0,
            O + 50_060.0,
            Ok(vec![far]),
            Vec::new(),
            None,
        );
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "the workspace started over");
    }

    /// Files added to the data held: measured again.
    #[test]
    fn files_added_to_the_data_measure_again() {
        let dir = std::env::temp_dir().join(format!(
            "qn-magnitude-due-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("more.mseed");
        let more = Trace::new(
            qn_core::Nslc::new("TW", "NACB", "", "BHN"),
            LONG.0,
            1.0,
            vec![1.0; 600],
        );
        let bytes =
            qn_mseed::write_traces(&[more], qn_mseed::Encoding::Float32, 512).expect("miniSEED");
        std::fs::write(&path, bytes).expect("write miniSEED");
        let (mut actor, analysis) = desk(true);
        actor.load_mseed(vec![path], true);
        std::fs::remove_dir_all(&dir).expect("remove temp dir");
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
    }

    /// The spans a magnitude job fetches for itself join the data held
    /// while it waits: that is no change, so it runs once and nothing is
    /// fetched or measured again.
    #[test]
    fn the_jobs_own_span_fetch_is_no_change() {
        let (url, asked) = service(Listing::Stations);
        let (mut actor, jobs, analysis, _events) = desk_holding(Some(&url), true, SHORT);
        at_once(&mut actor);
        actor.follow_magnitude_inputs();
        let fetch = jobs.try_recv().expect("the span fetch");
        assert!(matches!(fetch, Job::DeskSpans { .. }));
        assert_eq!(started(&analysis), 0, "waits for the span");
        work(&mut actor, fetch);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        finish(&mut actor);
        for _ in 0..3 {
            actor.follow_magnitude_inputs();
        }
        assert_eq!(started(&analysis), 0, "measured once");
        assert!(jobs.try_recv().is_err(), "fetched once");
        let lines = asked
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.starts_with("TW NACB"))
            .count();
        assert_eq!(lines, 1);
    }

    /// An auto-pick that relocated the current event measured it: nothing
    /// more. One that only changed it leaves its magnitudes due. (The new
    /// origin is near TW.NACB, so no distant P is picked after it.)
    #[test]
    fn an_auto_pick_measures_what_it_relocated() {
        for (measured, runs) in [(true, 0), (false, 1)] {
            let (mut actor, analysis) = desk(true);
            let current = actor.session.current_id().to_string();
            let mut workspace = actor.session.workspace().clone();
            if let Some(event) = workspace.event_mut(&current) {
                let mut near = origin_at(24.0);
                near.hypo.lon = 121.0;
                event.origin = Some(near);
            }
            actor.active = Some(ActiveJob::for_test(9));
            actor.session.mark_pending("picking");
            actor.on_analysis_done(
                9,
                AnalysisResult::Pick(Ok(AutoOutcome {
                    workspace,
                    summary: AutoSummary {
                        events: 1,
                        measured: if measured {
                            vec![current.clone()]
                        } else {
                            Vec::new()
                        },
                        ..AutoSummary::default()
                    },
                })),
            );
            assert!(actor.far.is_none() && actor.active.is_none());
            actor.follow_magnitude_inputs();
            assert_eq!(started(&analysis), runs, "measured: {measured}");
        }
    }

    /// Cancelling drops what was due: the job stops and nothing starts in
    /// its place until the next change.
    #[test]
    fn cancelling_drops_what_was_due() {
        let (mut actor, analysis) = desk(true);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        actor.refresh_responses(false);
        actor.cancel_requested();
        let id = actor.active.as_ref().expect("still ending").id();
        actor.on_analysis_done(id, AnalysisResult::Cancelled);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
        assert_eq!(key(&actor).as_deref(), Some("event.cancelled"));
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "the next change measures");
    }

    /// Measured from inputs that still hold: the result is applied, and
    /// nothing more runs.
    #[test]
    fn a_result_from_unchanged_inputs_is_applied() {
        let (mut actor, analysis) = desk(true);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        let id = running(&actor);
        measured(&mut actor, id, 4.2);
        assert_eq!(values(&actor), [4.2]);
        assert!(actor.session.view().measuring.is_none());
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
    }

    /// While it measures, the picks stay editable: a placed, moved,
    /// reweighted and deleted pick, undo and redo all apply; the run goes
    /// on, and no prerequisite says a job runs.
    #[test]
    fn edits_are_accepted_while_it_measures() {
        let (mut actor, analysis) = desk(true);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        let job = running(&actor);
        let view = actor.session.view();
        assert_eq!(view.pending, None);
        assert_eq!(
            view.measuring.map(|m| m.stage).as_deref(),
            Some("magnitudes")
        );
        let busy = |m: &Option<MessageView>| m.as_ref().is_some_and(|m| m.key == "event.busy");
        let p = &view.prerequisites;
        assert!(!busy(&p.locate) && !busy(&p.autopick) && !busy(&p.magnitudes));
        assert!(
            actor
                .global_stations_block()
                .is_none_or(|m| m.key != "event.busy")
        );

        actor.on_command(EngineCommand::PlacePick {
            nslc: nacb(),
            phase: qn_core::Phase::S,
            time: O + 600.0,
        });
        let (id, time, _) = nacb_pick(&actor, qn_core::Phase::S).expect("placed");
        assert_eq!(time, O + 600.0);
        actor.on_command(EngineCommand::MovePick {
            id: id.clone(),
            time: O + 610.0,
        });
        assert_eq!(
            nacb_pick(&actor, qn_core::Phase::S).map(|p| p.1),
            Some(O + 610.0)
        );
        actor.on_command(EngineCommand::SetWeight {
            id: id.clone(),
            weight: 3,
        });
        assert_eq!(nacb_pick(&actor, qn_core::Phase::S).map(|p| p.2), Some(3));
        actor.on_command(EngineCommand::Undo);
        assert_ne!(nacb_pick(&actor, qn_core::Phase::S).map(|p| p.2), Some(3));
        actor.on_command(EngineCommand::Redo);
        assert_eq!(nacb_pick(&actor, qn_core::Phase::S).map(|p| p.2), Some(3));
        actor.on_command(EngineCommand::DeletePick { id });
        assert!(nacb_pick(&actor, qn_core::Phase::S).is_none());
        assert_ne!(key(&actor).as_deref(), Some("event.busy"));
        actor.follow_magnitude_inputs();
        assert_eq!(running(&actor), job, "the run goes on");
        assert!(actor.session.measuring());
        assert_eq!(started(&analysis), 0);
    }

    /// An edit while it measures: its result is dropped (the event keeps
    /// what it had) and it runs once more, from the edited event.
    #[test]
    fn an_edit_while_measuring_drops_the_result_and_runs_once_more() {
        let (mut actor, analysis) = desk(true);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        let first = running(&actor);
        actor.on_command(EngineCommand::PlacePick {
            nslc: nacb(),
            phase: qn_core::Phase::S,
            time: O + 600.0,
        });
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "waits for the running job");
        measured(&mut actor, first, 4.2);
        assert!(values(&actor).is_empty(), "dropped");
        assert!(actor.session.view().measuring.is_none());
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "once more");
        let second = running(&actor);
        measured(&mut actor, second, 4.3);
        assert_eq!(values(&actor), [4.3]);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
    }

    /// An edit while it waits for its spans: dropped before its job starts,
    /// then measured once from the edited event, without fetching again.
    #[test]
    fn an_edit_while_waiting_drops_the_run_before_its_job() {
        let (url, _asked) = service(Listing::Stations);
        let (mut actor, jobs, analysis, _events) = desk_holding(Some(&url), true, SHORT);
        at_once(&mut actor);
        actor.follow_magnitude_inputs();
        let fetch = jobs.try_recv().expect("the span fetch");
        assert_eq!(measuring(&actor).as_deref(), Some("loading"));
        actor.on_command(EngineCommand::PlacePick {
            nslc: nacb(),
            phase: qn_core::Phase::S,
            time: O + 600.0,
        });
        assert!(nacb_pick(&actor, qn_core::Phase::S).is_some(), "accepted");
        work(&mut actor, fetch);
        assert_eq!(started(&analysis), 0, "dropped before its job");
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        assert!(jobs.try_recv().is_err(), "the span is held");
    }

    /// 重新定位 while it measures supersedes it: the location runs (and
    /// locks), the run's late result is ignored, and the location's own
    /// magnitudes stand; nothing runs after it.
    #[test]
    fn a_location_while_measuring_supersedes_it() {
        let (mut actor, analysis) = desk(true);
        relocatable(&mut actor);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        let job = running(&actor);
        actor.on_command(EngineCommand::Locate {
            model: String::new(),
            station_terms: false,
        });
        assert!(matches!(analysis.try_recv(), Ok(AnalysisJob::Locate(_))));
        assert!(!actor.session.measuring());
        assert_eq!(actor.session.view().pending.as_deref(), Some("locating"));
        measured(&mut actor, job, 9.9);
        assert!(values(&actor).is_empty(), "ignored");
        assert_eq!(actor.session.view().pending.as_deref(), Some("locating"));
        let locate = running(&actor);
        actor.on_analysis_done(
            locate,
            AnalysisResult::Locate(Ok(Located::for_test(origin_at(44.0)))),
        );
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0, "the location measured them");
    }

    /// Switching events drops the run at once, and its late result is
    /// ignored; the event made current is measured instead.
    #[test]
    fn switching_events_drops_the_run() {
        let (mut actor, analysis) = desk(true);
        let first = actor.session.current_id().to_string();
        let auto = Event {
            id: "qn-b".into(),
            origin: Some(origin_at(43.0)),
            ..Event::default()
        };
        assert!(actor.session.add_auto("qn-b", auto));
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "the opened event");
        let job = running(&actor);
        actor.on_command(EngineCommand::SelectEvent { id: first.clone() });
        assert_eq!(actor.session.current_id(), first, "accepted");
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1, "the event made current");
        assert_ne!(running(&actor), job);
        measured(&mut actor, job, 9.9);
        assert!(values(&actor).is_empty(), "ignored");
        assert!(actor.session.measuring(), "its own run goes on");
    }

    /// Changes keep the run waiting until they have settled.
    #[test]
    fn a_burst_of_changes_waits_to_settle() {
        let (mut actor, analysis) = desk(true);
        actor.cfg.magnitude_settle = Duration::from_secs(3600);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
        let wake = actor.magnitude_wake().expect("a wake-up");
        assert!(wake > Instant::now() + Duration::from_secs(3000));
        actor.magnitude_due.since = Instant::now().checked_sub(Duration::from_secs(7200));
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 1);
        assert!(
            actor.magnitude_wake().is_none(),
            "nothing due while it runs"
        );
    }

    /// A streaming engine leaves its events' magnitudes to the monitor.
    #[test]
    fn a_streaming_engine_does_not_follow() {
        let (mut actor, _jobs, analysis, _events) = desk_holding(None, false, LONG);
        actor.cfg.offline = false;
        at_once(&mut actor);
        actor.follow_magnitude_inputs();
        actor.session.set_origin(origin_at(44.0), Vec::new(), false);
        actor.refresh_responses(false);
        actor.follow_magnitude_inputs();
        assert_eq!(started(&analysis), 0);
        assert!(actor.magnitude_wake().is_none());
    }

    /// A message the next result would contradict does not come back.
    #[test]
    fn only_lasting_messages_carry_over() {
        for key in [
            "event.no_magnitude",
            "event.no_data",
            "event.loading",
            "event.busy",
            "event.cancelled",
        ] {
            assert!(!carries_over(&MessageView::new(key)), "{key}");
        }
        for key in ["event.opened", "event.global_model", "event.auto_result"] {
            assert!(carries_over(&MessageView::new(key)), "{key}");
        }
    }

    #[test]
    fn the_scope_stations_compare_with_their_responses() {
        let (mut actor, _analysis) = desk(true);
        let before = actor.scope_station_text();
        assert_eq!(before.len(), 1, "NACB; S05 has no station");
        assert_eq!(before, actor.scope_station_text(), "NaN equals itself");
        if let Some(station) = actor.stations.iter_mut().find(|s| s.id.sta == "NACB") {
            station.channels.push(qn_core::ChannelInfo::default());
        }
        assert_ne!(before, actor.scope_station_text());
    }
}
