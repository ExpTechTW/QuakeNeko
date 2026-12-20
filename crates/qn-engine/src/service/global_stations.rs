//! 加入全球測站 ([`crate::EngineCommand::AddGlobalStations`]): the global
//! broadband stations a distant event's teleseismic magnitudes read, added
//! to the scope in one step.
//!
//! The job runs in three steps, each on the archive workers, and its
//! progress follows them: the session's station service lists the
//! candidates (`global_query`, [`crate::global_stations::station_query`]);
//! at most 30 are chosen for azimuthal coverage
//! ([`crate::global_stations::select`]) and their records and responses
//! fetched (`global_adding`, a count of stations); then they join the scope
//! and the magnitudes are computed as any magnitude job is
//! ([`Actor::compute_magnitudes_noting`]), waiting for their data with its
//! loading counts where the session reads an archive. Their P is picked and
//! the event located again first when they read one ([`super::far_picks`]).
//!
//! A review desk holds only what it fetched, so its stations' records are
//! fetched here, over each one's teleseismic span
//! ([`Actor::spans_for`]), and join the data held as a history fetch over
//! it would ([`Actor::take_fetched`]). A streaming session records the
//! stations and their responses, and its archive loads the records.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use qn_core::{Epoch, Hypocenter, Nslc, Station, StationId, Trace};
use qn_net::{DataRequest, FdsnClient, StationQuery};

use crate::event::MessageView;
use crate::global_stations::{self as choose, AZIMUTH_BINS, Candidate};
use crate::history::{Answers, fetch_chunk, redact_url};
use crate::sources::fdsn_endpoints_in_priority;

use super::Actor;
use super::analysis::ModelNames;
use super::far_picks::{FarCause, Pass};
use super::history_fetch::{fetch_and_cache_fdsn_responses, merge_station_responses};
use super::jobs::Job;
use super::source_test::validate_http_base_url;

/// The session's pending job while the stations are listed and fetched.
pub(super) const PENDING: &str = "global_stations";
/// The progress stage while the station services list the candidates.
const STAGE_QUERY: &str = "global_query";
/// The progress stage while the chosen stations' records and responses are
/// fetched; its count is stations.
const STAGE_ADDING: &str = "global_adding";
/// A station service gets at least this long: a 100° annulus over five
/// networks lists hundreds of channels.
pub(super) const MIN_TIMEOUT: Duration = Duration::from_secs(60);
/// Channels per dataselect and response request.
const FETCH_CHUNK: usize = 6;
/// Requests in flight at once.
const FETCH_WORKERS: usize = 4;

/// The request under way and what the station service last listed.
#[derive(Default)]
pub(super) struct GlobalStations {
    seq: u64,
    run: Option<Run>,
    found: Option<Found>,
}

impl GlobalStations {
    /// Forgets the request under way (cancelled, or the event replaced): a
    /// fetch still running stops at its next request, and its answer is
    /// ignored.
    pub(super) fn drop_run(&mut self) {
        if let Some(run) = self.run.take() {
            run.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// The run answering `seq`, when it is still the one under way.
    fn run_for(&self, seq: u64) -> Option<&Run> {
        self.run.as_ref().filter(|run| run.seq == seq)
    }

    /// What was listed for the origin at `hypo`.
    fn found_for(&self, hypo: &Hypocenter) -> Option<&Found> {
        self.found
            .as_ref()
            .filter(|found| found.origin == origin_key(hypo))
    }
}

/// One 加入全球測站 request.
struct Run {
    seq: u64,
    cancel: Arc<AtomicBool>,
    stage: Stage,
}

enum Stage {
    /// The station services being asked, in order.
    Query(Vec<FdsnClient>),
    /// The stations chosen, each with its teleseismic span, being fetched
    /// from the service that listed them; and how many chosen ones were
    /// left out for want of a span.
    Fetch {
        chosen: Vec<(Candidate, (Epoch, Epoch))>,
        skipped: usize,
    },
}

/// The candidates the station service listed for one origin, and those
/// that were tried and gave nothing (no record, or no travel time to work
/// out a span from): neither is offered again for that origin.
struct Found {
    origin: [u64; 3],
    candidates: Vec<Candidate>,
    tried: BTreeSet<StationId>,
}

/// An origin as the listing remembers it: time and epicentre, bit for bit.
fn origin_key(hypo: &Hypocenter) -> [u64; 3] {
    [hypo.time.to_bits(), hypo.lat.to_bits(), hypo.lon.to_bits()]
}

/// What the station services answered to 加入全球測站's query.
#[derive(Debug)]
pub(super) enum GlobalListing {
    /// The first service in order that listed a global station
    /// ([`choose::candidates`]): its index and its stations.
    Found {
        service: usize,
        stations: Vec<Station>,
    },
    /// No service listed one: those that answered with none, and those that
    /// failed with their errors (`service: error`), services named without
    /// credentials.
    Nothing {
        empty: Vec<String>,
        failed: Vec<String>,
    },
}

/// Asks `clients` in order for `query` until one lists a global station for
/// an origin at `hypo` ([`GlobalListing`]).
pub(super) fn list_global_stations(
    clients: &[FdsnClient],
    query: &StationQuery,
    hypo: &Hypocenter,
) -> GlobalListing {
    let mut empty = Vec::new();
    let mut failed = Vec::new();
    for (service, client) in clients.iter().enumerate() {
        let name = redact_url(client.base_url());
        match client.stations(query) {
            Ok(stations) if !choose::candidates(&stations, hypo).is_empty() => {
                return GlobalListing::Found { service, stations };
            }
            Ok(_) => {
                log::info!("global stations: {name} lists none for this origin");
                empty.push(name);
            }
            Err(err) => {
                log::warn!("global stations: {name} failed: {err}");
                failed.push(format!("{name}: {err}"));
            }
        }
    }
    GlobalListing::Nothing { empty, failed }
}

/// One channel's record to fetch: a global station's teleseismic span, or
/// the part of a desk station's span its record does not hold.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SpanRequest {
    pub(super) nslc: Nslc,
    pub(super) t0: Epoch,
    pub(super) t1: Epoch,
}

/// Fetches `requests` from `client`, [`FETCH_CHUNK`] channels a request
/// (every piece of a channel in the same one) and [`FETCH_WORKERS`]
/// requests at a time: their records when `waveforms` (dataselect), and
/// always their responses, which go to the response store
/// ([`fetch_and_cache_fdsn_responses`]). After each request `report` hears
/// its channels and the channels done out of all of them. Stops between
/// requests once `cancel` is set. Returns the records, `Err` when every
/// dataselect failed (its last error), and the stations the responses
/// described. 加入全球測站 and the desk's teleseismic spans both fetch
/// here.
pub(super) fn fetch_spans(
    client: &FdsnClient,
    requests: &[SpanRequest],
    waveforms: bool,
    cancel: &AtomicBool,
    report: &(dyn Fn(&[Nslc], u32, u32) + Sync),
) -> (Result<Vec<Trace>, String>, Vec<Station>) {
    struct Gathered {
        traces: Vec<Trace>,
        stations: Vec<Station>,
        error: Option<String>,
        answered: bool,
    }
    let mut by_channel: BTreeMap<&Nslc, Vec<&SpanRequest>> = BTreeMap::new();
    for request in requests {
        by_channel.entry(&request.nslc).or_default().push(request);
    }
    let channels: Vec<(&Nslc, Vec<&SpanRequest>)> = by_channel.into_iter().collect();
    let chunks: Vec<&[(&Nslc, Vec<&SpanRequest>)]> = channels.chunks(FETCH_CHUNK).collect();
    let total = u32::try_from(channels.len()).unwrap_or(u32::MAX);
    let next = AtomicUsize::new(0);
    let done = AtomicU32::new(0);
    let gathered = Mutex::new(Gathered {
        traces: Vec::new(),
        stations: Vec::new(),
        error: None,
        answered: false,
    });
    let label = redact_url(client.base_url());
    std::thread::scope(|scope| {
        for _ in 0..FETCH_WORKERS.min(chunks.len()) {
            scope.spawn(|| {
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    let Some(chunk) = chunks.get(next.fetch_add(1, Ordering::SeqCst)) else {
                        break;
                    };
                    let pieces: Vec<&SpanRequest> = chunk
                        .iter()
                        .flat_map(|(_, list)| list.iter().copied())
                        .collect();
                    let mut traces = Vec::new();
                    let error = if waveforms {
                        let reqs: Vec<DataRequest> = pieces
                            .iter()
                            .map(|r| DataRequest::from_nslc(&r.nslc, r.t0, r.t1))
                            .collect();
                        fetch_chunk(client, &label, &reqs, &mut traces, &mut Answers::default())
                    } else {
                        None
                    };
                    let nslcs: Vec<Nslc> = chunk.iter().map(|(nslc, _)| (*nslc).clone()).collect();
                    let t0 = pieces.iter().map(|r| r.t0).fold(f64::INFINITY, f64::min);
                    let t1 = pieces
                        .iter()
                        .map(|r| r.t1)
                        .fold(f64::NEG_INFINITY, f64::max);
                    let stations = fetch_and_cache_fdsn_responses(
                        0,
                        client,
                        client.base_url(),
                        &nslcs,
                        t0,
                        t1,
                        None,
                    );
                    {
                        let mut out = gathered.lock().unwrap_or_else(PoisonError::into_inner);
                        out.traces.extend(traces);
                        merge_station_responses(&mut out.stations, stations);
                        match error {
                            Some(text) => out.error = Some(text),
                            None => out.answered = true,
                        }
                    }
                    let count = u32::try_from(nslcs.len()).unwrap_or(u32::MAX);
                    report(
                        &nslcs,
                        done.fetch_add(count, Ordering::SeqCst) + count,
                        total,
                    );
                }
            });
        }
    });
    let out = gathered
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    let traces = match out.error {
        Some(text) if waveforms && !out.answered && out.traces.is_empty() => Err(text),
        _ => Ok(out.traces),
    };
    (traces, out.stations)
}

impl Actor {
    /// [`crate::EngineCommand::AddGlobalStations`]: refused with the reason
    /// [`Self::global_stations_block`] gives; else the station services
    /// ([`Self::global_station_urls`]) are asked in order for the candidates.
    pub(super) fn add_global_stations(&mut self) {
        if self.refuse_if_busy() {
            return;
        }
        if let Some(why) = self.global_stations_block() {
            self.say(why);
            return;
        }
        // The magnitude run gives way: the chain measures them at its end.
        self.supersede_magnitudes();
        let Some(hypo) = self.current_hypo() else {
            return;
        };
        let timeout = self.cfg.fdsn_timeout.max(MIN_TIMEOUT);
        let clients: Vec<FdsnClient> = self
            .global_station_urls()
            .iter()
            .map(|url| FdsnClient::new_with_timeout(url, timeout))
            .collect();
        self.global_stations.drop_run();
        self.global_stations.seq += 1;
        let seq = self.global_stations.seq;
        let cancel = Arc::new(AtomicBool::new(false));
        self.global_stations.run = Some(Run {
            seq,
            cancel,
            stage: Stage::Query(clients.clone()),
        });
        self.session.mark_pending(PENDING);
        self.reset_progress_gate();
        self.update_progress(STAGE_QUERY, 0, 0);
        let job = Job::GlobalStations {
            seq,
            clients,
            query: choose::station_query(&hypo),
            hypo,
        };
        if self.jobs.send(job).is_err() {
            self.global_failed(
                MessageView::new("event.error").arg("text", "archive workers have stopped"),
            );
        }
    }

    /// Why 加入全球測站 cannot run now, if it cannot: a job is running
    /// (`event.busy`); the event has no origin (`event.locate_first`); every
    /// station the station service listed for this origin is in the scope
    /// already, or was tried (`event.global_stations_all_in_scope`); or the
    /// session has no station service (`event.global_stations_no_fdsn`: a
    /// desk of imported files without a configured FDSN source).
    pub(super) fn global_stations_block(&self) -> Option<MessageView> {
        if self.session.is_busy() {
            return Some(MessageView::new("event.busy"));
        }
        let Some(hypo) = self.current_hypo() else {
            return Some(MessageView::new("event.locate_first"));
        };
        if let Some(found) = self.global_stations.found_for(&hypo)
            && choose::remaining(&found.candidates, &self.global_in_scope()) == 0
        {
            return Some(MessageView::new("event.global_stations_all_in_scope"));
        }
        if !self.has_global_station_service() {
            return Some(MessageView::new("event.global_stations_no_fdsn"));
        }
        None
    }

    /// The FDSN station services 加入全球測站 asks, in order, each once: a
    /// streaming session's FDSN sources (in priority order), the service
    /// the desk's last history fetch read, then the enabled configured
    /// sources with an FDSN service. Only HTTP(S) URLs; the same service
    /// (case, spaces and a trailing `/` aside) is listed once.
    fn global_station_urls(&self) -> Vec<String> {
        let mut urls: Vec<String> = Vec::new();
        let mut add = |url: &str| {
            let url = url.trim();
            if validate_http_base_url(url).is_ok() && !urls.iter().any(|u| same_service(u, url)) {
                urls.push(url.to_string());
            }
        };
        for client in self.monitor_fdsn_clients() {
            add(client.base_url());
        }
        if let Some(url) = &self.history_fdsn {
            add(url);
        }
        if let Some(shared) = &self.cfg.shared
            && let Ok(sources) = shared.config.sources()
        {
            for url in fdsn_endpoints_in_priority(sources.iter()) {
                add(&url);
            }
        }
        urls
    }

    /// Whether [`Self::global_station_urls`] lists any, reading the
    /// settings only when the session itself has no service.
    fn has_global_station_service(&self) -> bool {
        let valid = |url: &str| validate_http_base_url(url.trim()).is_ok();
        self.monitor_fdsn_clients()
            .iter()
            .any(|client| valid(client.base_url()))
            || self.history_fdsn.as_deref().is_some_and(valid)
            || !self.global_station_urls().is_empty()
    }

    /// The current event's hypocentre, when it has a finite one.
    fn current_hypo(&self) -> Option<Hypocenter> {
        self.session
            .workspace()
            .current()
            .origin
            .as_ref()
            .map(|origin| origin.hypo)
            .filter(|h| h.time.is_finite() && h.lat.is_finite() && h.lon.is_finite())
    }

    /// The stations not offered again: those in the scope, and those tried
    /// for this origin that gave nothing.
    fn global_in_scope(&self) -> BTreeSet<StationId> {
        let mut ids: BTreeSet<StationId> = self
            .session
            .channels()
            .iter()
            .map(Nslc::station_id)
            .collect();
        if let Some(found) = self
            .current_hypo()
            .and_then(|hypo| self.global_stations.found_for(&hypo))
        {
            ids.extend(found.tried.iter().cloned());
        }
        ids
    }

    /// Ends the request with `message`.
    fn global_failed(&mut self, message: MessageView) {
        self.global_stations.run = None;
        self.reset_progress_gate();
        self.fail(message);
    }

    /// The station services answered: from the first that listed global
    /// stations the stations to add are chosen, each with its teleseismic
    /// span, and fetched. When none did: `event.global_stations_failed`
    /// naming each service and its error when every one failed, else
    /// `event.global_stations_none` naming those that listed none.
    pub(super) fn on_global_query(&mut self, seq: u64, listing: GlobalListing) {
        let Some(run) = self.global_stations.run_for(seq) else {
            return;
        };
        let Stage::Query(clients) = &run.stage else {
            return;
        };
        let cancel = Arc::clone(&run.cancel);
        let (client, listed) = match listing {
            GlobalListing::Found { service, stations } => match clients.get(service) {
                Some(client) => (client.clone(), stations),
                None => return,
            },
            GlobalListing::Nothing { empty, failed } => {
                let message = if empty.is_empty() {
                    MessageView::new("event.global_stations_failed").arg("text", failed.join("; "))
                } else {
                    MessageView::new("event.global_stations_none").arg("services", empty.join(", "))
                };
                self.global_failed(message);
                return;
            }
        };
        let Some(hypo) = self.current_hypo() else {
            self.global_failed(MessageView::new("event.locate_first"));
            return;
        };
        let candidates = choose::candidates(&listed, &hypo);
        if candidates.is_empty() {
            self.global_failed(
                MessageView::new("event.global_stations_none")
                    .arg("services", redact_url(client.base_url())),
            );
            return;
        }
        let tried = self
            .global_stations
            .found_for(&hypo)
            .map(|found| found.tried.clone())
            .unwrap_or_default();
        self.global_stations.found = Some(Found {
            origin: origin_key(&hypo),
            candidates,
            tried,
        });
        let in_scope = self.global_in_scope();
        let chosen = self
            .global_stations
            .found
            .as_ref()
            .map(|found| choose::select(&found.candidates, &in_scope))
            .unwrap_or_default();
        if chosen.is_empty() {
            self.global_failed(MessageView::new("event.global_stations_all_in_scope"));
            return;
        }
        let spans = self.spans_for(chosen.iter().map(|c| (&c.nslc, &c.station)));
        let (with_span, without): (Vec<Candidate>, Vec<Candidate>) = chosen
            .into_iter()
            .partition(|c| spans.contains_key(&c.nslc));
        self.note_tried(without.iter());
        let skipped = without.len();
        let chosen: Vec<(Candidate, (Epoch, Epoch))> = with_span
            .into_iter()
            .filter_map(|c| spans.get(&c.nslc).map(|&span| (c, span)))
            .collect();
        if chosen.is_empty() {
            self.global_failed(MessageView::new("event.global_stations_no_data"));
            return;
        }
        let requests: Vec<SpanRequest> = chosen
            .iter()
            .map(|(c, (t0, t1))| SpanRequest {
                nslc: c.nslc.clone(),
                t0: *t0,
                t1: *t1,
            })
            .collect();
        let total = u32::try_from(requests.len()).unwrap_or(u32::MAX);
        if let Some(run) = self.global_stations.run.as_mut() {
            run.stage = Stage::Fetch { chosen, skipped };
        }
        self.update_progress(STAGE_ADDING, 0, total);
        let job = Job::GlobalFetch {
            seq,
            client: Box::new(client),
            requests,
            waveforms: self.offline_mode,
            cancel,
        };
        if self.jobs.send(job).is_err() {
            self.global_failed(
                MessageView::new("event.error").arg("text", "archive workers have stopped"),
            );
        }
    }

    /// Stations of the fetch done out of all of them.
    pub(super) fn on_global_progress(&mut self, seq: u64, done: u32, total: u32) {
        if self
            .global_stations
            .run_for(seq)
            .is_some_and(|run| matches!(run.stage, Stage::Fetch { .. }))
        {
            self.update_progress(STAGE_ADDING, done, total);
        }
    }

    /// The chosen stations' records and responses arrived: the stations
    /// with data join the data held (a desk) or the registry (a streaming
    /// session), then the scope, with the note saying what was added. Their
    /// P is picked round the origin's AK135 times, the event relocated and
    /// its magnitudes computed (`far_picks`); with nothing to pick, the
    /// magnitudes alone.
    pub(super) fn on_global_fetch(
        &mut self,
        seq: u64,
        traces: Result<Vec<Trace>, String>,
        responses: Vec<Station>,
    ) {
        if !self
            .global_stations
            .run_for(seq)
            .is_some_and(|run| matches!(run.stage, Stage::Fetch { .. }))
        {
            return;
        }
        let Some(Run {
            stage: Stage::Fetch { chosen, skipped },
            ..
        }) = self.global_stations.run.take()
        else {
            return;
        };
        let mut missing = skipped;
        let mut known: Vec<Station> = chosen.iter().map(|(c, _)| c.station.clone()).collect();
        merge_station_responses(&mut known, responses);
        let added: Vec<(Candidate, (Epoch, Epoch))> = if self.offline_mode {
            let traces = match traces {
                Ok(traces) => traces,
                Err(text) => {
                    self.global_failed(
                        MessageView::new("event.global_stations_fetch_failed").arg("text", text),
                    );
                    return;
                }
            };
            for (c, (t0, t1)) in &chosen {
                self.desk_spans.note_asked(&c.nslc, *t0, *t1);
            }
            let with_data: BTreeSet<Nslc> = traces
                .iter()
                .filter(|t| !t.data.is_empty())
                .map(|t| t.nslc.clone())
                .collect();
            let (added, empty): (Vec<_>, Vec<_>) = chosen
                .into_iter()
                .partition(|(c, _)| with_data.contains(&c.nslc));
            self.note_tried(empty.iter().map(|(c, _)| c));
            missing += empty.len();
            if added.is_empty() {
                self.global_failed(MessageView::new("event.global_stations_no_data"));
                return;
            }
            let held = self
                .offline_span
                .or_else(|| self.session.window())
                .unwrap_or((f64::INFINITY, f64::NEG_INFINITY));
            let span = added
                .iter()
                .fold(held, |(lo, hi), (_, (t0, t1))| (lo.min(*t0), hi.max(*t1)));
            self.take_fetched(traces, known, span, true);
            self.refresh_station_qc(true);
            added
        } else {
            self.station_registry.record(&known);
            chosen
        };
        let Some(mut scope) = self
            .session
            .scope()
            .cloned()
            .or_else(|| self.current_scope())
        else {
            self.global_failed(MessageView::new("event.locate_first"));
            return;
        };
        for (candidate, _) in &added {
            if !scope.channels.contains(&candidate.nslc) {
                scope.channels.push(candidate.nslc.clone());
            }
        }
        self.session.set_scope(Some(scope));
        self.sync_scope();
        if !self.offline_mode {
            self.rebuild_stations();
        }
        self.emit_frames();
        let stations: Vec<Candidate> = added.into_iter().map(|(c, _)| c).collect();
        let note = added_note(&stations, missing);
        self.session.stop_running();
        self.reset_progress_gate();
        // Their P round the origin's AK135 times, then a relocation
        // (`far_picks`); without any to pick, the magnitudes alone.
        let targets = self.far_targets(stations.iter().map(|c| &c.nslc), true);
        if targets.is_empty() {
            self.compute_magnitudes_noting(note);
            return;
        }
        self.session.note(note);
        self.start_far_picks(targets, FarCause::Global { stations, missing }, Pass::First);
    }

    /// Notes `candidates` as tried for the current origin: they gave
    /// nothing and are not offered again.
    fn note_tried<'a>(&mut self, candidates: impl Iterator<Item = &'a Candidate>) {
        let Some(hypo) = self.current_hypo() else {
            return;
        };
        if let Some(found) = self
            .global_stations
            .found
            .as_mut()
            .filter(|found| found.origin == origin_key(&hypo))
        {
            found.tried.extend(candidates.map(|c| c.nslc.station_id()));
        }
    }
}

/// Whether `a` and `b` name the same service: case, surrounding spaces and
/// a trailing `/` aside.
fn same_service(a: &str, b: &str) -> bool {
    let norm = |url: &str| url.trim().trim_end_matches('/').to_ascii_lowercase();
    norm(a) == norm(b)
}

/// What was added: `event.global_stations_added` with the count, the
/// distance range in whole degrees and the azimuth bins covered out of
/// [`AZIMUTH_BINS`]; `event.global_stations_added_missing` with `missing`,
/// the chosen stations that gave nothing, when there were some.
pub(super) fn added_note(stations: &[Candidate], missing: usize) -> MessageView {
    coverage_note(
        if missing > 0 {
            "event.global_stations_added_missing"
        } else {
            "event.global_stations_added"
        },
        stations,
        missing,
    )
}

/// [`added_note`] once the added stations were picked and the event
/// relocated (`far_picks`): `event.global_stations_relocated` (or
/// `_missing`) with, besides, `picked`, the stations that read a P, and
/// the models the last location used (`model`, `far_model`;
/// [`ModelNames`]). When the second pass read `again` of those P (and the
/// event was located once more), the key ends in `_again` and has
/// `again`.
pub(super) fn relocated_note(
    stations: &[Candidate],
    missing: usize,
    picked: usize,
    again: usize,
    models: &ModelNames,
) -> MessageView {
    let key = match (missing > 0, again > 0) {
        (true, false) => "event.global_stations_relocated_missing",
        (false, false) => "event.global_stations_relocated",
        (true, true) => "event.global_stations_relocated_missing_again",
        (false, true) => "event.global_stations_relocated_again",
    };
    let note = coverage_note(key, stations, missing).arg("picked", picked);
    models.onto(if again > 0 {
        note.arg("again", again)
    } else {
        note
    })
}

/// `key` with the count of `stations`, their distance range in whole
/// degrees, the azimuth bins covered out of [`AZIMUTH_BINS`] and, when
/// some chosen stations gave nothing, `missing`.
fn coverage_note(key: &str, stations: &[Candidate], missing: usize) -> MessageView {
    let coverage = choose::coverage(stations);
    let mut note = MessageView::new(key)
        .arg("count", stations.len())
        .arg(
            "min",
            format!("{:.0}", coverage.map_or(f64::NAN, |c| c.min_deg)),
        )
        .arg(
            "max",
            format!("{:.0}", coverage.map_or(f64::NAN, |c| c.max_deg)),
        )
        .arg("bins", coverage.map_or(0, |c| c.bins))
        .arg("of", AZIMUTH_BINS);
    if missing > 0 {
        note = note.arg("missing", missing);
    }
    note
}

#[cfg(test)]
pub(super) mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use crossbeam_channel::{Receiver, unbounded};
    use qn_core::{Origin, Phase, geo};

    use super::*;
    use crate::event::Scope;
    use crate::service::analysis::AnalysisJob;
    use crate::service::jobs::fetch_worker;
    use crate::service::{EngineConfig, EngineEvent, ManualClock};

    // A M7 east of Hokkaido, located in AK135; the desk holds TW.NACB with
    // its P pick and has IU.S05 in the scope already.

    /// The origin time.
    pub(crate) const O: Epoch = 1_797_598_485.0;

    pub(crate) fn hypo() -> Hypocenter {
        Hypocenter {
            time: O,
            lat: 44.03,
            lon: 147.61,
            depth_km: 10.0,
        }
    }

    pub(crate) fn nacb() -> Nslc {
        Nslc::new("TW", "NACB", "", "BHZ")
    }

    fn s05() -> Nslc {
        Nslc::new("IU", "S05", "00", "BHZ")
    }

    /// One channel row of the station service's text answer for a station
    /// `deg` degrees from the epicentre at azimuth `az`.
    fn row(net: &str, sta: &str, cha: &str, az: f64, deg: f64) -> String {
        let h = hypo();
        let (lat, lon) = geo::destination(h.lat, h.lon, az, deg * geo::KM_PER_DEG);
        format!(
            "{net}|{sta}|00|{cha}|{lat:.4}|{lon:.4}|100|0|0|-90|STS-2|1.5e9|1|M/S|20|2000-01-01T00:00:00|\n"
        )
    }

    /// The station service's channels: IU.S00–S11 40° away, one per
    /// azimuth bin (15°, 45°, …); II.T00 at 51°, bin 0; IU.HH with HHZ only
    /// at 60°, bin 3; IU.NEAR 1° away and XX.OTHER, never taken.
    pub(crate) fn listing() -> String {
        let mut text = String::from(
            "#Network|Station|Location|Channel|Latitude|Longitude|Elevation|Depth|Azimuth|Dip|SensorDescription|Scale|ScaleFreq|ScaleUnits|SampleRate|StartTime|EndTime\n",
        );
        for i in 0..12 {
            let az = 15.0 + 30.0 * f64::from(i);
            text.push_str(&row("IU", &format!("S{i:02}"), "BHZ", az, 40.0));
        }
        text.push_str(&row("II", "T00", "BHZ", 20.0, 51.0));
        text.push_str(&row("IU", "HH", "HHZ", 100.0, 60.0));
        text.push_str(&row("IU", "NEAR", "BHZ", 50.0, 1.0));
        text.push_str(&row("XX", "OTHER", "BHZ", 80.0, 30.0));
        text
    }

    /// What the station service answers to the listing.
    #[derive(Clone, Copy)]
    pub(crate) enum Listing {
        Stations,
        Empty,
        Broken,
    }

    /// A channel's record over a span, as the loopback service answers it.
    pub(crate) type Record = Arc<dyn Fn(&Nslc, Epoch, Epoch) -> Trace + Send + Sync>;

    /// A loopback FDSN service: the station listing as `listing` says, no
    /// responses (204), and for every dataselect line except IU.S07's a
    /// record over its whole span at 1 Hz. Returns its URL and the requests
    /// it got (`METHOD path` and, for a POST, its body lines).
    pub(crate) fn service(listing: Listing) -> (String, Arc<Mutex<Vec<String>>>) {
        service_with(
            listing,
            Arc::new(|nslc: &Nslc, t0: Epoch, t1: Epoch| {
                let n = ((t1 - t0).ceil() as usize).max(1);
                Trace::new(nslc.clone(), t0, 1.0, vec![1.0; n])
            }),
        )
    }

    /// [`service`] answering each dataselect line with `record`.
    pub(crate) fn service_with(
        listing: Listing,
        record: Record,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let (head, body) = loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break (String::new(), String::new()),
                        Ok(k) => raw.extend_from_slice(&buf[..k]),
                    }
                    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
                    let len: usize = head
                        .to_ascii_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + len {
                        let body = String::from_utf8_lossy(&raw[end + 4..end + 4 + len]);
                        break (head, body.into_owned());
                    }
                };
                let line = head.lines().next().unwrap_or("").to_string();
                let mut words = line.split_whitespace();
                let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                log.lock().unwrap().push(format!("{method} {path}"));
                let (status, payload) = if path.contains("/dataselect/") {
                    let mut out = Vec::new();
                    for req in body.lines().filter(|l| !l.trim().is_empty()) {
                        log.lock().unwrap().push(req.to_string());
                        let f: Vec<&str> = req.split_whitespace().collect();
                        if f.len() < 6 || f[1] == "S07" {
                            continue;
                        }
                        let t0 = qn_core::time::parse(f[4]).unwrap();
                        let t1 = qn_core::time::parse(f[5]).unwrap();
                        let loc = if f[2] == "--" { "" } else { f[2] };
                        let trace = record(&Nslc::new(f[0], f[1], loc, f[3]), t0, t1);
                        out.extend(
                            qn_mseed::write_traces(&[trace], qn_mseed::Encoding::Float32, 512)
                                .unwrap(),
                        );
                    }
                    if out.is_empty() {
                        (204, out)
                    } else {
                        (200, out)
                    }
                } else if path.contains("level=response") {
                    (204, Vec::new())
                } else {
                    match listing {
                        Listing::Stations => (200, listing_bytes()),
                        Listing::Empty => (204, Vec::new()),
                        Listing::Broken => (500, b"station service down".to_vec()),
                    }
                };
                let head = format!(
                    "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });
        (format!("http://{addr}"), asked)
    }

    fn listing_bytes() -> Vec<u8> {
        listing().into_bytes()
    }

    /// The desk's analysis jobs and notices, as [`desk_holding`] returns
    /// them.
    pub(crate) type Desk = (
        Actor,
        Receiver<Job>,
        Receiver<AnalysisJob>,
        Receiver<EngineEvent>,
    );

    /// [`desk_holding`] with TW.NACB held over its whole teleseismic span
    /// (from 600 s before the origin to 4000 s after it).
    pub(crate) fn desk(fdsn: Option<&str>, located: bool) -> Desk {
        desk_holding(fdsn, located, (O - 600.0, O + 4000.0))
    }

    /// A review desk (offline, no sources) whose last history fetch read
    /// `fdsn`: TW.NACB held over `held` at 1 Hz with its P pick 370 s after
    /// the origin, the event located in AK135 when `located`, the scope
    /// TW.NACB and IU.S05. Returns the desk, the jobs it sends the archive
    /// workers and the analysis worker, and its notices.
    pub(crate) fn desk_holding(
        fdsn: Option<&str>,
        located: bool,
        held: (Epoch, Epoch),
    ) -> (
        Actor,
        Receiver<Job>,
        Receiver<AnalysisJob>,
        Receiver<EngineEvent>,
    ) {
        let (events, events_rx) = unbounded();
        let (jobs, jobs_rx) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let mut actor = Actor::new(
            EngineConfig {
                offline: true,
                ..EngineConfig::default()
            },
            Arc::new(ManualClock::new(O + 86_400.0)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        actor.history_fdsn = fdsn.map(str::to_string);
        let samples = vec![1.0; (held.1 - held.0).round() as usize];
        actor.take_fetched(
            vec![Trace::new(nacb(), held.0, 1.0, samples)],
            vec![Station::new("TW", "NACB", 24.1738, 121.5947, 130.0)],
            held,
            false,
        );
        assert_eq!(
            actor.session.place(nacb(), Phase::P, O + 370.0),
            crate::event::EditResult::Applied
        );
        if located {
            actor.session.set_origin(
                Origin {
                    hypo: hypo(),
                    velocity_model: "AK135".into(),
                    ..Origin::default()
                },
                Vec::new(),
                false,
            );
        }
        actor.session.set_scope(Some(Scope {
            t0: O - 30.0,
            t1: O + 150.0,
            channels: vec![nacb(), s05()],
        }));
        actor.sync_scope();
        (actor, jobs_rx, analysis_rx, events_rx)
    }

    /// Runs `job` on an archive worker and hands its answers to the actor.
    pub(crate) fn work(actor: &mut Actor, job: Job) {
        let (job_tx, job_rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        job_tx.send(job).unwrap();
        drop(job_tx);
        fetch_worker(job_rx, out_tx);
        for out in out_rx.try_iter() {
            actor.on_job(out);
        }
    }

    /// Runs `job` on the analysis worker and hands its messages to the
    /// actor.
    pub(crate) fn analyse(actor: &mut Actor, job: AnalysisJob) {
        let (job_tx, job_rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        job_tx.send(job).unwrap();
        drop(job_tx);
        crate::service::analysis::analysis_worker(job_rx, out_tx);
        for msg in out_rx.try_iter() {
            actor.on_msg(msg);
        }
    }

    pub(crate) fn message(actor: &Actor) -> Option<MessageView> {
        actor.session.message().cloned()
    }

    pub(crate) fn key(actor: &Actor) -> Option<String> {
        message(actor).map(|m| m.key)
    }

    /// The magnitude run's stage, while it waits or measures; it locks
    /// nothing.
    pub(crate) fn measuring(actor: &Actor) -> Option<String> {
        let view = actor.session.view();
        assert_eq!(view.pending, None, "the magnitude run locks nothing");
        view.measuring.map(|m| m.stage)
    }

    /// The progress stages the notices showed, in order, each once: the
    /// jobs' and the magnitude run's.
    pub(crate) fn stages(events: &Receiver<EngineEvent>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for event in events.try_iter() {
            if let EngineEvent::EventChanged(view) = event
                && let Some(progress) = view.progress.as_ref().or(view.measuring.as_ref())
                && out.last() != Some(&progress.stage)
            {
                out.push(progress.stage.clone());
            }
        }
        out
    }

    /// The desk lists the global stations, chooses the 13 outside the
    /// scope (IU.S05 is in it; IU.NEAR is too near and XX is no global
    /// network), fetches each one's teleseismic span with its responses,
    /// adds the 12 that had data to the data held and the scope, with the
    /// note: count, distance range, bins covered, and the one station
    /// without data. Their P is picked round its AK135 time; the 1 Hz
    /// records carry no onset, so nothing is relocated and the magnitudes
    /// start with the note. Asking again finds every station in the scope
    /// or tried.
    #[test]
    fn a_desk_adds_the_stations_with_data_and_computes_the_magnitudes() {
        let (url, asked) = service(Listing::Stations);
        let (mut actor, jobs, analysis, events) = desk(Some(&url), true);
        assert_eq!(actor.global_stations_block(), None);
        actor.add_global_stations();
        assert_eq!(actor.session.view().pending.as_deref(), Some(PENDING));
        let query = jobs.try_recv().expect("the station query");
        assert!(matches!(query, Job::GlobalStations { .. }));
        work(&mut actor, query);
        let fetch = jobs.try_recv().expect("the fetch");
        let Job::GlobalFetch {
            requests,
            waveforms,
            ..
        } = &fetch
        else {
            panic!("not a fetch");
        };
        assert!(*waveforms, "a desk fetches the records");
        let mut chosen: Vec<String> = requests.iter().map(|r| r.nslc.to_string()).collect();
        chosen.sort();
        let mut want: Vec<String> = (0..12)
            .filter(|i| *i != 5)
            .map(|i| format!("IU.S{i:02}.00.BHZ"))
            .chain(["II.T00.00.BHZ".into(), "IU.HH.00.HHZ".into()])
            .collect();
        want.sort();
        assert_eq!(chosen, want);
        // From the surface waves' noise window before the origin to the
        // surface waves themselves, 20-odd minutes after it.
        for r in requests {
            assert!(
                r.t0 < O && r.t1 > O + 1_200.0,
                "{} {} {}",
                r.nslc,
                r.t0,
                r.t1
            );
        }
        work(&mut actor, fetch);

        let note = message(&actor).expect("the note");
        assert_eq!(note.key, "event.global_stations_added_missing");
        let arg = |name: &str| note.args.get(name).cloned().unwrap_or_default();
        assert_eq!(
            (arg("count"), arg("min"), arg("max"), arg("bins"), arg("of")),
            (
                "12".into(),
                "40".into(),
                "60".into(),
                "10".into(),
                "12".into()
            )
        );
        assert_eq!(arg("missing"), "1");
        let scope = actor.session.channels().to_vec();
        assert_eq!(scope.len(), 2 + 12);
        assert!(scope.contains(&Nslc::new("IU", "HH", "00", "HHZ")));
        assert!(!scope.contains(&Nslc::new("IU", "S07", "00", "BHZ")));
        assert!(
            actor
                .subscribed
                .contains(&Nslc::new("II", "T00", "00", "BHZ"))
        );
        assert!(
            actor
                .stations
                .iter()
                .any(|s| s.id.sta == "T00" && s.lat.is_finite())
        );
        assert_eq!(
            actor.session.view().pending.as_deref(),
            Some(super::super::far_picks::STAGE)
        );
        let far = analysis.try_recv().expect("the far picking");
        assert!(matches!(far, AnalysisJob::FarPick(_)));
        analyse(&mut actor, far);
        assert_eq!(
            key(&actor).as_deref(),
            Some("event.global_stations_added_missing")
        );
        assert_eq!(measuring(&actor).as_deref(), Some("magnitudes"));
        assert!(matches!(
            analysis.try_recv(),
            Ok(AnalysisJob::Magnitudes(_))
        ));
        assert_eq!(
            stages(&events),
            ["global_query", "global_adding", "far_picking", "magnitudes"]
        );
        let asked = asked.lock().unwrap().clone();
        assert!(
            asked
                .iter()
                .any(|a| a.starts_with("GET ") && a.contains("level=channel"))
        );
        assert!(asked.iter().any(|a| a.contains("level=response")));
        assert!(
            asked
                .iter()
                .any(|a| a.starts_with("POST ") && a.contains("dataselect"))
        );
        assert!(jobs.try_recv().is_err(), "nothing picked or located");

        actor.active = None;
        actor.session.stop_running();
        assert_eq!(
            actor.global_stations_block().map(|m| m.key),
            Some("event.global_stations_all_in_scope".into())
        );
    }

    /// A streaming session whose sources are the station services at
    /// `urls`, in that order, with the desk's event and scope.
    fn streaming(urls: &[&str]) -> (Actor, Receiver<Job>, Receiver<EngineEvent>) {
        let (events, events_rx) = unbounded();
        let (jobs, jobs_rx) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let mut actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(O + 86_400.0)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        for (i, url) in urls.iter().enumerate() {
            let config = crate::sources::DataSourceConfig {
                id: format!("archive{i}"),
                name: format!("archive {i}"),
                protocol: crate::sources::SourceProtocol::Fdsn,
                enabled: true,
                auto_connect: true,
                endpoint: (*url).into(),
                fdsn: String::new(),
                discover_taiwan: false,
                filter: String::new(),
                poll_secs: 10,
                use_seedlink: false,
                use_fdsn: true,
                streams: Vec::new(),
            };
            actor.sources.push(crate::service::ActiveSource {
                fdsn_client: config.effective_fdsn().map(FdsnClient::new),
                config,
                phase: crate::service::LinkPhase::Connected,
                detail: String::new(),
                subscribed: Vec::new(),
                discover_pending: false,
                ws_client: None,
                stations: Vec::new(),
                stations_pending: false,
                last_poll: None,
                poll_in_flight: false,
            });
        }
        actor.stations = vec![Station::new("TW", "NACB", 24.1738, 121.5947, 130.0)];
        actor.subscribed = vec![nacb()];
        assert_eq!(
            actor.session.place(nacb(), Phase::P, O + 370.0),
            crate::event::EditResult::Applied
        );
        actor.session.set_origin(
            Origin {
                hypo: hypo(),
                velocity_model: "AK135".into(),
                ..Origin::default()
            },
            Vec::new(),
            false,
        );
        actor.session.set_scope(Some(Scope {
            t0: O - 30.0,
            t1: O + 150.0,
            channels: vec![nacb(), s05()],
        }));
        actor.sync_scope();
        (actor, jobs_rx, events_rx)
    }

    /// A streaming session asks its source's station service, fetches only
    /// the responses (its archive loads the records), records the 13
    /// chosen stations, adds them to the scope and waits for their data as
    /// the magnitudes do.
    #[test]
    fn a_streaming_session_records_the_stations_and_waits_for_their_data() {
        let (url, asked) = service(Listing::Stations);
        let (mut actor, jobs, _) = streaming(&[&url]);
        assert_eq!(actor.global_station_urls(), std::slice::from_ref(&url));
        actor.add_global_stations();
        work(&mut actor, jobs.try_recv().expect("the station query"));
        let fetch = jobs.try_recv().expect("the fetch");
        assert!(matches!(
            fetch,
            Job::GlobalFetch {
                waveforms: false,
                ..
            }
        ));
        work(&mut actor, fetch);
        assert_eq!(actor.session.channels().len(), 2 + 13);
        assert!(
            actor
                .station_registry
                .get(&StationId::new("IU", "S07"))
                .is_some_and(|s| s.lat.is_finite())
        );
        assert!(
            actor
                .stations
                .iter()
                .any(|s| s.id.sta == "HH" && s.lat.is_finite())
        );
        assert!(actor.session.magnitudes_waiting);
        assert!(
            actor
                .magnitude_spans
                .contains_key(&Nslc::new("IU", "S07", "00", "BHZ"))
        );
        assert!(
            !asked
                .lock()
                .unwrap()
                .iter()
                .any(|a| a.contains("dataselect")),
            "the records come through the archive"
        );
    }

    /// The services are asked in order until one lists a global station:
    /// the first lists none, so the stations come from the second and only
    /// it is asked for their responses. When every service lists none the
    /// message names them; when every one fails it names each with its
    /// error; when one lists none and the other fails, none was found.
    #[test]
    fn the_services_are_asked_in_order_until_one_lists_stations() {
        let (empty, asked_empty) = service(Listing::Empty);
        let (full, asked_full) = service(Listing::Stations);
        let (mut actor, jobs, _) = streaming(&[&empty, &full]);
        assert_eq!(actor.global_station_urls(), [empty.clone(), full.clone()]);
        actor.add_global_stations();
        work(&mut actor, jobs.try_recv().expect("the station query"));
        work(&mut actor, jobs.try_recv().expect("the fetch"));
        assert_eq!(actor.session.channels().len(), 2 + 13);
        assert!(actor.session.magnitudes_waiting);
        let asked_empty = asked_empty.lock().unwrap().clone();
        assert!(asked_empty.iter().any(|a| a.contains("level=channel")));
        assert!(
            !asked_empty.iter().any(|a| a.contains("level=response")),
            "{asked_empty:?}"
        );
        let asked_full = asked_full.lock().unwrap().clone();
        assert!(asked_full.iter().any(|a| a.contains("level=channel")));
        assert!(asked_full.iter().any(|a| a.contains("level=response")));

        for (listings, want, arg, named) in [
            (
                [Listing::Empty, Listing::Empty],
                "event.global_stations_none",
                "services",
                [true, true],
            ),
            (
                [Listing::Broken, Listing::Broken],
                "event.global_stations_failed",
                "text",
                [true, true],
            ),
            (
                [Listing::Broken, Listing::Empty],
                "event.global_stations_none",
                "services",
                [false, true],
            ),
        ] {
            let (a, _) = service(listings[0]);
            let (b, _) = service(listings[1]);
            let (mut actor, jobs, _) = streaming(&[&a, &b]);
            actor.add_global_stations();
            work(&mut actor, jobs.try_recv().expect("the station query"));
            let note = message(&actor).expect("the message");
            assert_eq!(note.key, want);
            let detail = note.args.get(arg).cloned().unwrap_or_default();
            assert_eq!(
                [detail.contains(&a), detail.contains(&b)],
                named,
                "{detail}"
            );
            assert!(jobs.try_recv().is_err());
            assert_eq!(actor.session.view().pending, None);
            assert_eq!(actor.session.channels(), [nacb(), s05()]);
        }
    }

    /// A station service that fails, or lists no global station, ends the
    /// job with its own message and adds nothing.
    #[test]
    fn a_failing_or_empty_station_service_says_so() {
        for (listing, want) in [
            (Listing::Broken, "event.global_stations_failed"),
            (Listing::Empty, "event.global_stations_none"),
        ] {
            let (url, _) = service(listing);
            let (mut actor, jobs, analysis, _) = desk(Some(&url), true);
            actor.add_global_stations();
            work(&mut actor, jobs.try_recv().expect("the station query"));
            assert_eq!(key(&actor).as_deref(), Some(want));
            assert_eq!(actor.session.view().pending, None);
            assert!(jobs.try_recv().is_err());
            assert!(analysis.try_recv().is_err());
            assert_eq!(actor.session.channels(), [nacb(), s05()]);
        }
        let (url, _) = service(Listing::Broken);
        let (mut actor, jobs, _, _) = desk(Some(&url), true);
        actor.add_global_stations();
        work(&mut actor, jobs.try_recv().expect("the station query"));
        let text = message(&actor).and_then(|m| m.args.get("text").cloned());
        assert!(text.is_some_and(|t| t.contains("500")));
    }

    /// Without an origin, or in a desk of imported files with no FDSN
    /// source, the command is refused with the reason and nothing is sent;
    /// the view carries the same reason.
    #[test]
    fn no_origin_or_no_station_service_refuses() {
        let (mut actor, jobs, _, events) = desk(None, true);
        let why = Some("event.global_stations_no_fdsn".to_string());
        assert_eq!(actor.global_stations_block().map(|m| m.key), why);
        actor.add_global_stations();
        assert_eq!(key(&actor), why);
        assert!(jobs.try_recv().is_err());
        let shown = events.try_iter().find_map(|event| match event {
            EngineEvent::EventChanged(view) => Some(view.global_stations.block),
            _ => None,
        });
        assert_eq!(shown.flatten().map(|m| m.key), why);

        let (mut actor, jobs, _, _) = desk(Some("http://127.0.0.1:9"), false);
        let why = Some("event.locate_first".to_string());
        assert_eq!(actor.global_stations_block().map(|m| m.key), why);
        actor.add_global_stations();
        assert_eq!(key(&actor), why);
        assert!(jobs.try_recv().is_err());

        // A station service that is no HTTP URL is none.
        let (actor, _, _, _) = desk(Some("seedlink.example:18000"), true);
        assert_eq!(
            actor.global_stations_block().map(|m| m.key),
            Some("event.global_stations_no_fdsn".into())
        );
    }

    /// A desk without a history fetch asks the first enabled configured
    /// source with an FDSN service (EarthScope among the built-ins).
    #[test]
    fn a_desk_without_a_history_fetch_uses_the_configured_sources() {
        let (mut actor, _, _, _) = desk(None, true);
        actor.cfg.shared =
            Some(crate::SharedState::in_memory(crate::ClockSpec::System).expect("store"));
        assert_eq!(
            actor.global_station_urls().first().map(String::as_str),
            Some(qn_net::EARTHSCOPE_FDSN)
        );
        assert_eq!(actor.global_stations_block(), None);
    }

    /// The services are listed in order, each once: the desk's history
    /// service, then the configured ones less the same service written
    /// with another case or a trailing `/`. Nothing is contacted.
    #[test]
    fn the_services_are_listed_in_order_and_once() {
        let history = "https://Service.EarthScope.org/".to_string();
        let (mut actor, _, _, _) = desk(Some(&history), true);
        let shared = crate::SharedState::in_memory(crate::ClockSpec::System).expect("store");
        let configured =
            fdsn_endpoints_in_priority(shared.config.sources().expect("sources").iter());
        assert!(configured.iter().any(|u| u == qn_net::EARTHSCOPE_FDSN));
        actor.cfg.shared = Some(shared);
        let mut want = vec![history.clone()];
        want.extend(
            configured
                .into_iter()
                .filter(|u| !same_service(u, &history)),
        );
        assert_eq!(actor.global_station_urls(), want);
        assert!(same_service(
            " http://a.example/fdsn/ ",
            "HTTP://A.example/fdsn"
        ));
        assert!(!same_service(
            "http://a.example/fdsn",
            "http://a.example/fdsnws"
        ));
    }

    /// Cancelling while the station service is asked ends the job at once;
    /// its answer, arriving later, is ignored.
    #[test]
    fn cancelling_drops_the_request() {
        let (url, _) = service(Listing::Stations);
        let (mut actor, jobs, analysis, _) = desk(Some(&url), true);
        actor.add_global_stations();
        let query = jobs.try_recv().expect("the station query");
        actor.cancel_requested();
        assert_eq!(key(&actor).as_deref(), Some("event.cancelled"));
        assert_eq!(actor.session.view().pending, None);
        work(&mut actor, query);
        assert!(jobs.try_recv().is_err());
        assert!(analysis.try_recv().is_err());
        assert_eq!(key(&actor).as_deref(), Some("event.cancelled"));
        assert_eq!(actor.session.channels(), [nacb(), s05()]);
    }

    /// The fetch splits the requests six stations at a time, reports each
    /// one's stations done, and returns every record; a dataselect that
    /// fails for every request is the error, and a cancelled fetch stops
    /// before its first request.
    #[test]
    fn the_fetch_reports_each_request_and_stops_when_cancelled() {
        let (url, _) = service(Listing::Stations);
        let client = FdsnClient::new_with_timeout(&url, Duration::from_secs(5));
        let requests: Vec<SpanRequest> = (0..8)
            .map(|i| SpanRequest {
                nslc: Nslc::new("IU", &format!("S{i:02}"), "00", "BHZ"),
                t0: O + 100.0,
                t1: O + 400.0,
            })
            .collect();
        let reports = Mutex::new(Vec::new());
        let report = |nslcs: &[Nslc], done: u32, total: u32| {
            reports.lock().unwrap().push((nslcs.len(), done, total));
        };
        let (traces, stations) =
            fetch_spans(&client, &requests, true, &AtomicBool::new(false), &report);
        let mut got: Vec<String> = traces
            .expect("records")
            .iter()
            .map(|t| t.nslc.sta.clone())
            .collect();
        got.sort();
        assert_eq!(got, ["S00", "S01", "S02", "S03", "S04", "S05", "S06"]);
        assert!(stations.is_empty(), "no responses");
        // Two requests (six channels, then two), answering in either order.
        let mut reports = reports.into_inner().unwrap();
        reports.sort_unstable();
        assert_eq!(reports.iter().map(|r| r.0).collect::<Vec<_>>(), [2, 6]);
        assert!(reports.iter().all(|r| r.2 == 8));
        assert_eq!(reports.iter().map(|r| r.1).max(), Some(8));

        let (traces, _) = fetch_spans(
            &client,
            &requests,
            true,
            &AtomicBool::new(true),
            &|_, _, _| {},
        );
        assert_eq!(traces, Ok(Vec::new()));

        let dead = FdsnClient::new_with_timeout("http://127.0.0.1:9", Duration::from_secs(2));
        let (traces, _) = fetch_spans(
            &dead,
            &requests,
            true,
            &AtomicBool::new(false),
            &|_, _, _| {},
        );
        assert!(traces.is_err());
        let (traces, _) = fetch_spans(
            &dead,
            &requests,
            false,
            &AtomicBool::new(false),
            &|_, _, _| {},
        );
        assert_eq!(traces, Ok(Vec::new()), "without records nothing fails");
    }
}
