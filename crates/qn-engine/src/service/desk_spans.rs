//! The review desk's teleseismic spans. A desk holds only what it fetched
//! or imported, and a distant station's teleseismic magnitudes read a
//! record far longer than a local event's window. So before a desk's
//! magnitude job runs (when their inputs change, [`super::magnitude_due`],
//! or after a location), the part of each distant scope vertical's
//! teleseismic span ([`Actor::spans_for`]) its record lacks is fetched,
//! with the responses, from the service the desk's last history fetch read
//! ([`Actor::history_fdsn`]), as 加入全球測站 fetches its stations
//! ([`super::global_stations::fetch_spans`]), and joins the data held as a
//! history fetch over it would ([`Actor::take_fetched`]): the picks stay.
//! The job's loading counts wait for those channels.
//!
//! A desk of imported files alone has no such service and reads what its
//! files hold. A span asked for once is not asked again while the data held
//! stays, whatever the service answered, and a span held is never asked.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use qn_core::{Epoch, Nslc, Station, Trace};
use qn_net::FdsnClient;

use super::Actor;
use super::analysis::Spans;
use super::global_stations::{MIN_TIMEOUT, SpanRequest};
use super::jobs::Job;
use super::source_test::validate_http_base_url;

/// Pieces shorter than this, s, are not fetched: a sample or two at the
/// edge of a record.
const MIN_PIECE_S: f64 = 1.0;

/// The fetch under way and the spans already asked for.
#[derive(Default)]
pub(super) struct DeskSpans {
    seq: u64,
    run: Option<DeskRun>,
    /// Per channel, the spans asked for since the data held was last
    /// replaced: by this fetch or by 加入全球測站.
    asked: BTreeMap<Nslc, Vec<(Epoch, Epoch)>>,
}

/// One fetch: its pieces, and the channels whose answer has not come yet.
struct DeskRun {
    seq: u64,
    cancel: Arc<AtomicBool>,
    requests: Vec<SpanRequest>,
    owed: BTreeSet<Nslc>,
}

impl DeskSpans {
    /// Forgets the fetch under way (the magnitude job cancelled or
    /// dropped): it stops at its next request and its answer is ignored.
    pub(super) fn drop_run(&mut self) {
        if let Some(run) = self.run.take() {
            run.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// [`Self::drop_run`], and forgets the spans asked for: the data held
    /// was replaced.
    pub(super) fn forget(&mut self) {
        self.drop_run();
        self.asked.clear();
    }

    /// Notes `[t0, t1]` of `nslc` as asked for: not asked again.
    pub(super) fn note_asked(&mut self, nslc: &Nslc, t0: Epoch, t1: Epoch) {
        self.asked.entry(nslc.clone()).or_default().push((t0, t1));
    }

    /// Whether the fetch under way still owes `nslc` its answer.
    pub(super) fn owes(&self, nslc: &Nslc) -> bool {
        self.run.as_ref().is_some_and(|run| run.owed.contains(nslc))
    }

    /// The fetch answering `seq`, when it is still the one under way.
    fn run_for(&mut self, seq: u64) -> Option<&mut DeskRun> {
        self.run.as_mut().filter(|run| run.seq == seq)
    }
}

/// The parts of `span` outside every one of `taken`, each at least
/// [`MIN_PIECE_S`] long, in time order.
fn subtract(span: (Epoch, Epoch), taken: &[(Epoch, Epoch)]) -> Vec<(Epoch, Epoch)> {
    let mut parts = vec![span];
    for &(a, b) in taken {
        parts = parts
            .into_iter()
            .flat_map(|(t0, t1)| {
                let mut out = Vec::with_capacity(2);
                if a > t0 {
                    out.push((t0, t1.min(a)));
                }
                if b < t1 {
                    out.push((t0.max(b), t1));
                }
                out
            })
            .filter(|(t0, t1)| t1 - t0 >= MIN_PIECE_S)
            .collect();
    }
    parts
}

impl Actor {
    /// The service a desk fetches its teleseismic spans from: the one its
    /// last history fetch read, when it is an HTTP(S) URL. None outside a
    /// desk, and in a desk of imported files alone.
    pub(super) fn desk_span_service(&self) -> Option<String> {
        if !self.offline_mode {
            return None;
        }
        self.history_fdsn
            .as_deref()
            .map(str::trim)
            .filter(|url| validate_http_base_url(url).is_ok())
            .map(str::to_string)
    }

    /// The pieces of `spans` (up to now) a desk's records lack: before the
    /// first sample held and after the last, the whole span for a channel
    /// with none, less what was asked for already.
    pub(super) fn desk_pieces(&self, spans: &Spans) -> Vec<SpanRequest> {
        let now = self.effective_now();
        let mut out = Vec::new();
        for (nslc, &(t0, t1)) in spans {
            let t1 = t1.min(now);
            if !(t1 - t0).is_finite() || t1 - t0 < MIN_PIECE_S {
                continue;
            }
            let mut taken: Vec<(Epoch, Epoch)> = self
                .store
                .buffer(nslc)
                .and_then(|buffer| Some((buffer.start()?, buffer.end()?)))
                .into_iter()
                .collect();
            if let Some(asked) = self.desk_spans.asked.get(nslc) {
                taken.extend(asked.iter().copied());
            }
            out.extend(
                subtract((t0, t1), &taken)
                    .into_iter()
                    .map(|(t0, t1)| SpanRequest {
                        nslc: nslc.clone(),
                        t0,
                        t1,
                    }),
            );
        }
        out
    }

    /// Whether a waiting magnitude job waits for the desk's teleseismic
    /// spans: a fetch is under way, or one was just sent for the pieces of
    /// the job's spans the records lack ([`Self::desk_pieces`]) to the
    /// desk's service ([`Self::desk_span_service`]).
    pub(super) fn desk_spans_pending(&mut self) -> bool {
        if self.desk_spans.run.is_some() {
            return true;
        }
        let Some(url) = self.desk_span_service() else {
            return false;
        };
        let requests = self.desk_pieces(&self.magnitude_spans);
        if requests.is_empty() {
            return false;
        }
        let timeout = self.cfg.fdsn_timeout.max(MIN_TIMEOUT);
        self.desk_spans.seq += 1;
        let seq = self.desk_spans.seq;
        let cancel = Arc::new(AtomicBool::new(false));
        let job = Job::DeskSpans {
            seq,
            client: Box::new(FdsnClient::new_with_timeout(&url, timeout)),
            requests: requests.clone(),
            cancel: Arc::clone(&cancel),
        };
        if self.jobs.send(job).is_err() {
            log::warn!("desk spans: the archive workers have stopped");
            for r in &requests {
                self.desk_spans.note_asked(&r.nslc, r.t0, r.t1);
            }
            return false;
        }
        let owed = requests.iter().map(|r| r.nslc.clone()).collect();
        self.desk_spans.run = Some(DeskRun {
            seq,
            cancel,
            requests,
            owed,
        });
        true
    }

    /// `channels` of the fetch answered: they settle in the loading counts.
    pub(super) fn on_desk_progress(&mut self, seq: u64, channels: &[Nslc]) {
        let Some(run) = self.desk_spans.run_for(seq) else {
            return;
        };
        for nslc in channels {
            run.owed.remove(nslc);
        }
        self.pump_waiting();
    }

    /// The fetch ended: its records and responses join the data held, its
    /// pieces are not asked for again, and the magnitude job goes on with
    /// what is held. A failed fetch is logged; the job reads what is held.
    pub(super) fn on_desk_fetch(
        &mut self,
        seq: u64,
        traces: Result<Vec<Trace>, String>,
        responses: Vec<Station>,
    ) {
        if self.desk_spans.run_for(seq).is_none() {
            return;
        }
        let Some(run) = self.desk_spans.run.take() else {
            return;
        };
        for r in &run.requests {
            self.desk_spans.note_asked(&r.nslc, r.t0, r.t1);
        }
        match traces {
            Ok(traces) if traces.iter().any(|t| !t.data.is_empty()) => {
                let held = self
                    .offline_span
                    .or_else(|| self.session.window())
                    .unwrap_or((f64::INFINITY, f64::NEG_INFINITY));
                let span = traces
                    .iter()
                    .filter(|t| !t.data.is_empty())
                    .fold(held, |(lo, hi), t| {
                        (lo.min(t.start), hi.max(t.end_exclusive()))
                    });
                self.take_fetched(traces, responses, span, true);
                self.refresh_station_qc(true);
                self.emit_frames();
            }
            Ok(_) => log::info!(
                "desk spans: the service holds none of {} piece(s)",
                run.requests.len()
            ),
            Err(err) => log::warn!("desk spans: the fetch failed: {err}"),
        }
        self.pump_waiting();
    }
}

#[cfg(test)]
mod tests {
    use crossbeam_channel::Receiver;
    use qn_core::Phase;

    use super::*;
    use crate::service::analysis::{AnalysisJob, MagnitudeJob};
    use crate::service::global_stations::tests::{
        Listing, O, desk_holding, key, nacb, service, stages, work,
    };

    /// TW.NACB held from ten minutes before the origin to nine after: its
    /// teleseismic span (the surface waves at 30°, their noise window
    /// before P inside the record) ends some 15 minutes after the record.
    const SHORT: (Epoch, Epoch) = (O - 600.0, O + 540.0);
    /// TW.NACB held over its whole teleseismic span.
    const LONG: (Epoch, Epoch) = (O - 600.0, O + 4000.0);

    /// TW.NACB's teleseismic span for the desk's origin.
    fn nacb_span(actor: &Actor) -> (Epoch, Epoch) {
        let station = actor
            .stations
            .iter()
            .find(|s| s.id.sta == "NACB")
            .cloned()
            .expect("NACB");
        let nslc = nacb();
        actor
            .spans_for([(&nslc, &station)])
            .get(&nslc)
            .copied()
            .expect("NACB is distant")
    }

    fn stage(actor: &Actor) -> Option<(String, u32, u32)> {
        actor
            .session
            .progress()
            .map(|p| (p.stage.clone(), p.done, p.total))
    }

    fn magnitude_job(rx: &Receiver<AnalysisJob>) -> MagnitudeJob {
        match rx.try_recv() {
            Ok(AnalysisJob::Magnitudes(job)) => job,
            Ok(_) => panic!("another job"),
            Err(err) => panic!("no magnitude job: {err}"),
        }
    }

    /// The span `[first start, last end)` of `nslc`'s records in `traces`.
    fn read_of(traces: &[Trace], nslc: &Nslc) -> Option<(Epoch, Epoch)> {
        let parts: Vec<&Trace> = traces.iter().filter(|t| &t.nslc == nslc).collect();
        Some((
            parts.iter().map(|t| t.start).reduce(f64::min)?,
            parts.iter().map(|t| t.end_exclusive()).reduce(f64::max)?,
        ))
    }

    fn held(actor: &Actor, nslc: &Nslc) -> Option<(Epoch, Epoch)> {
        let buffer = actor.store.buffer(nslc)?;
        Some((buffer.start()?, buffer.end()?))
    }

    fn dataselect_lines(asked: &[String]) -> Vec<String> {
        asked
            .iter()
            .filter(|a| !a.starts_with("GET ") && !a.starts_with("POST "))
            .cloned()
            .collect()
    }

    /// A desk whose distant station holds only the first minutes: the
    /// magnitudes wait (loading, the station not yet settled) while the
    /// rest of its teleseismic span is fetched from the desk's history
    /// service, which joins the record with the pick kept; then the job
    /// reads the whole span. Computing again fetches nothing.
    #[test]
    fn a_short_record_gets_the_rest_of_its_span_before_the_magnitudes() {
        let (url, asked) = service(Listing::Stations);
        let (mut actor, jobs, analysis, events) = desk_holding(Some(&url), true, SHORT);
        let span = nacb_span(&actor);
        assert!(span.0 > SHORT.0 && span.1 > SHORT.1 + 600.0, "{span:?}");
        actor.compute_magnitudes();
        let fetch = jobs.try_recv().expect("the span fetch");
        let Job::DeskSpans { requests, .. } = &fetch else {
            panic!("not the desk's span fetch");
        };
        assert_eq!(
            requests,
            &[SpanRequest {
                nslc: nacb(),
                t0: SHORT.1,
                t1: span.1,
            }]
        );
        assert!(actor.session.magnitudes_waiting);
        assert_eq!(stage(&actor), Some(("loading".into(), 1, 2)));
        assert!(analysis.try_recv().is_err(), "the job waits for the span");

        work(&mut actor, fetch);
        let (t0, t1) = held(&actor, &nacb()).expect("held");
        assert!(t0 <= SHORT.0 + 1e-6 && t1 >= span.1 - 1e-6, "{t0} {t1}");
        assert!(
            actor
                .session
                .event()
                .picks
                .iter()
                .any(|p| p.nslc == nacb() && p.phase == Phase::P),
            "the pick stays"
        );
        assert!(!actor.session.magnitudes_waiting);
        let job = magnitude_job(&analysis);
        let (r0, r1) = read_of(job.traces(), &nacb()).expect("NACB read");
        // Within a sample (1 Hz) of each end.
        assert!(
            r0 <= span.0 + 1.0 && r1 >= span.1 - 1.0,
            "{r0} {r1} {span:?}"
        );
        assert_eq!(stages(&events), ["loading", "magnitudes"]);
        assert_eq!(key(&actor), None, "no channel named as missing");
        let lines = dataselect_lines(&asked.lock().unwrap());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("TW NACB -- BHZ"), "{lines:?}");

        actor.active = None;
        actor.session.stop_running();
        actor.compute_magnitudes();
        assert!(jobs.try_recv().is_err(), "the span is held now");
        let job = magnitude_job(&analysis);
        assert!(read_of(job.traces(), &nacb()).is_some());
        assert_eq!(dataselect_lines(&asked.lock().unwrap()).len(), 1);
    }

    /// A span the desk holds already is not fetched: the magnitudes start
    /// at once and the service hears nothing.
    #[test]
    fn a_span_held_already_fetches_nothing() {
        let (url, asked) = service(Listing::Stations);
        let (mut actor, jobs, analysis, _) = desk_holding(Some(&url), true, LONG);
        let span = nacb_span(&actor);
        assert!(span.0 >= LONG.0 && span.1 <= LONG.1, "{span:?}");
        actor.compute_magnitudes();
        assert!(jobs.try_recv().is_err());
        let job = magnitude_job(&analysis);
        assert!(read_of(job.traces(), &nacb()).is_some());
        actor.active = None;
        actor.session.stop_running();
        actor.magnitudes_after_locate();
        assert!(jobs.try_recv().is_err());
        assert!(
            analysis.try_recv().is_err(),
            "the location's magnitudes stand"
        );
        assert!(asked.lock().unwrap().is_empty());
    }

    /// A desk of imported files alone (no history service) reads what its
    /// files hold, after a location too, and names no channel missing.
    #[test]
    fn imported_files_alone_fetch_nothing() {
        let (mut actor, jobs, analysis, _) = desk_holding(None, true, SHORT);
        assert_eq!(actor.desk_span_service(), None);
        actor.compute_magnitudes();
        assert!(jobs.try_recv().is_err());
        let job = magnitude_job(&analysis);
        let (r0, r1) = read_of(job.traces(), &nacb()).expect("NACB read");
        assert!(r0 >= SHORT.0 - 1e-6 && r1 <= SHORT.1 + 1e-6);
        assert_eq!(key(&actor), None);
        actor.active = None;
        actor.session.stop_running();
        actor.magnitudes_after_locate();
        assert!(jobs.try_recv().is_err());
        assert!(analysis.try_recv().is_err());
    }

    /// After a location the desk fetches the spans its records lack and
    /// computes the magnitudes again, as the archive does.
    #[test]
    fn a_location_fetches_the_spans_the_records_lack() {
        let (url, _) = service(Listing::Stations);
        let (mut actor, jobs, analysis, _) = desk_holding(Some(&url), true, SHORT);
        actor.magnitudes_after_locate();
        assert!(matches!(jobs.try_recv(), Ok(Job::DeskSpans { .. })));
        assert!(actor.session.magnitudes_waiting);
        assert!(analysis.try_recv().is_err());
    }

    /// Cancelling while the span is fetched ends the wait; the fetch stops
    /// and its answer is ignored. A service that cannot be reached still
    /// lets the job read what is held.
    #[test]
    fn a_cancelled_or_failed_fetch_leaves_the_record_as_it_was() {
        let (url, _) = service(Listing::Stations);
        let (mut actor, jobs, analysis, _) = desk_holding(Some(&url), true, SHORT);
        actor.compute_magnitudes();
        let fetch = jobs.try_recv().expect("the span fetch");
        actor.cancel_requested();
        assert_eq!(key(&actor).as_deref(), Some("event.cancelled"));
        assert!(!actor.desk_spans.owes(&nacb()));
        work(&mut actor, fetch);
        assert_eq!(held(&actor, &nacb()), Some(SHORT));
        assert!(analysis.try_recv().is_err());
        assert!(!actor.session.magnitudes_waiting);

        let (mut actor, jobs, analysis, _) = desk_holding(Some("http://127.0.0.1:9"), true, SHORT);
        actor.compute_magnitudes();
        work(&mut actor, jobs.try_recv().expect("the span fetch"));
        assert_eq!(held(&actor, &nacb()), Some(SHORT));
        assert!(read_of(magnitude_job(&analysis).traces(), &nacb()).is_some());
        actor.active = None;
        actor.session.stop_running();
        actor.compute_magnitudes();
        assert!(
            jobs.try_recv().is_err(),
            "a span asked for is not asked again"
        );
    }

    /// Replacing the data held forgets the spans asked for.
    #[test]
    fn forgetting_clears_the_spans_asked_for() {
        let mut spans = DeskSpans::default();
        spans.note_asked(&nacb(), O, O + 100.0);
        assert!(!spans.asked.is_empty());
        spans.forget();
        assert!(spans.asked.is_empty() && spans.run.is_none());
    }

    #[test]
    fn subtract_leaves_the_parts_outside_and_drops_slivers() {
        assert_eq!(subtract((0.0, 100.0), &[]), [(0.0, 100.0)]);
        assert_eq!(
            subtract((0.0, 100.0), &[(20.0, 50.0)]),
            [(0.0, 20.0), (50.0, 100.0)]
        );
        assert_eq!(subtract((0.0, 100.0), &[(200.0, 300.0)]), [(0.0, 100.0)]);
        assert_eq!(subtract((0.0, 100.0), &[(-10.0, 99.5)]), []);
        assert_eq!(subtract((0.0, 100.0), &[(0.0, 40.0), (30.0, 100.0)]), []);
        assert_eq!(
            subtract((0.0, 100.0), &[(10.0, 20.0), (60.0, 70.0)]),
            [(0.0, 10.0), (20.0, 60.0), (70.0, 100.0)]
        );
    }
}
