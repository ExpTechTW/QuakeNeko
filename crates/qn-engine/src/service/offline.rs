//! Offline data: loading miniSEED files and fetching history windows.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use qn_core::{Epoch, Nslc, Station, Trace};

use crate::history::{HistoryFallbackSource, HistoryReport};
use crate::sources::SourceProtocol;
use crate::stations::{build_offline_stations, enrich_stations_from_response_db};

use super::Actor;
use super::api::{EngineEvent, HistoryProgressView, HistoryView, MseedLoadedView};
use super::history_probe::HistoryFetchTarget;
use super::jobs::Job;
use super::streams::sort_unique;

/// Runs `work` on threads that only imports use. The engine's thread waits
/// for it; the common threads finish a running pick before they take up
/// something new, and the engine would stand still as long.
fn on_import_threads<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    static THREADS: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
        let pool = rayon::ThreadPoolBuilder::new().thread_name(|i| format!("qn-import-{i}"));
        let pool = pool.build();
        pool.inspect_err(|e| log::warn!("import: no threads of its own ({e})"))
            .ok()
    });
    match &*THREADS {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

impl Actor {
    pub(super) fn load_mseed(&mut self, paths: Vec<PathBuf>, append: bool) {
        if paths.is_empty() {
            return;
        }
        self.go_offline();

        let mut expanded_paths: Vec<PathBuf> = Vec::with_capacity(paths.len());
        for path in paths {
            if path.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&path) {
                    let mut children: Vec<PathBuf> = rd
                        .filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| {
                            p.is_file()
                                && !p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .is_some_and(|n| n.starts_with('.'))
                        })
                        .collect();
                    children.sort();
                    expanded_paths.extend(children);
                }
            } else {
                expanded_paths.push(path);
            }
        }

        let mut decoded: Vec<Trace> = Vec::new();
        let mut decoded_stations: Vec<Station> = Vec::new();
        let mut loaded_names: Vec<String> = Vec::new();
        let mut loaded_formats: Vec<&'static str> = Vec::new();
        for path in &expanded_paths {
            let label = path
                .file_name()
                .and_then(|s| s.to_str())
                .map_or_else(|| path.display().to_string(), str::to_string);
            let read = |bytes: Vec<u8>| {
                on_import_threads(|| crate::waveform_io::read_waveform_file(path, &bytes))
            };
            match std::fs::read(path) {
                Ok(bytes) => match read(bytes) {
                    Ok(mut loaded) if !loaded.traces.is_empty() => {
                        // Before the next file is read.
                        for trace in &mut loaded.traces {
                            trace.data.pack();
                        }
                        decoded.extend(loaded.traces);
                        decoded_stations.extend(loaded.stations);
                        loaded_names.push(label);
                        if !loaded_formats.contains(&loaded.format) {
                            loaded_formats.push(loaded.format);
                        }
                    }
                    Ok(_) => self.problem(format!("{label}: no waveform records")),
                    Err(err) => self.problem(format!("{label}: {err}")),
                },
                Err(err) => self.problem(format!("{label}: {err}")),
            }
        }
        if decoded.is_empty() {
            return;
        }
        log::info!(
            target: "qn_engine::service",
            "waveform import: loaded {} file(s) [{}] -> {} trace(s)",
            loaded_names.len(),
            loaded_formats.join(", "),
            decoded.len(),
        );

        if !append {
            self.abandon_job();
            self.desk_spans.forget();
            self.history_fdsn = None;
            self.store.clear();
            self.subscribed.clear();
            self.stations.clear();
            self.offline_files.clear();
            self.offline_span = None;
            self.offline_traces = 0;
            self.session.clear_workspace();
        }

        let span = self
            .offline_span
            .unwrap_or((f64::INFINITY, f64::NEG_INFINITY));
        let (rates, (min_t, max_t)) = self.ingest_traces(decoded, span);
        for name in loaded_names {
            if !self.offline_files.contains(&name) {
                self.offline_files.push(name);
            }
        }
        if !(min_t.is_finite() && max_t.is_finite() && max_t > min_t) {
            return;
        }
        self.offline_span = Some((min_t, max_t));

        // Merge station metadata: file header coords, the stations already
        // loaded, what the engines learned (the shared registry), then the
        // global catalogue and the bundled GDMS stations.
        // The stations already loaded go in without what the response store
        // filled, which is filled again for the new span.
        let mut hints = decoded_stations;
        hints.extend(self.response_fills.stripped(&self.stations));
        self.rebuild_offline_stations(hints, &rates, 0.5 * (min_t + max_t));
        self.emit(EngineEvent::MseedLoaded(MseedLoadedView {
            files: self.offline_files.clone(),
            channels: self.subscribed.clone(),
            t0: min_t,
            t1: max_t,
            traces: self.offline_traces,
        }));
        self.refresh_station_qc(true);
        if !append {
            self.event_replaced();
        } else {
            self.emit_event();
            self.emit_frames();
            self.magnitudes_changed();
        }
    }

    /// Leaves the live sources for loaded data. They are forgotten with what
    /// was asked of them, so a late answer does not replace the streams and
    /// stations of that data.
    fn go_offline(&mut self) {
        self.stop_all_links();
        self.station_requests.clear();
        self.stations_pending = false;
        if !self.sources.is_empty() {
            self.sources.clear();
            self.emit_all_status();
        }
        self.offline_mode = true;
        self.store.set_offline(true);
        self.store.set_live(Vec::<Nslc>::new());
    }

    pub(super) fn fetch_history(
        &mut self,
        t0: Epoch,
        t1: Epoch,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
    ) {
        const HISTORY_MAX_S: f64 = 6.0 * 3600.0;

        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            self.emit_history(HistoryView::error(None, "invalid time range", None));
            return;
        }
        if t1 - t0 > HISTORY_MAX_S {
            self.emit_history(HistoryView::error(
                Some((t0, t1)),
                "time span exceeds 6 hours",
                None,
            ));
            return;
        }
        if targets.iter().all(|target| target.channels.is_empty()) {
            self.emit_history(HistoryView::error(
                Some((t0, t1)),
                "no stations selected",
                None,
            ));
            return;
        }

        self.go_offline();
        self.abandon_job();
        self.history_fdsn = history_fdsn_endpoint(&targets, &fallback_sources);

        let timeout = self.cfg.fdsn_timeout.max(Duration::from_secs(60));

        self.history_seq = self.history_seq.wrapping_add(1);
        let seq = self.history_seq;
        self.emit_history(HistoryView::loading(
            t0,
            t1,
            HistoryProgressView {
                stage: "discovering".into(),
                done: 0,
                total: 0,
                elapsed_s: 0.0,
                eta_s: None,
            },
        ));
        if self
            .jobs
            .send(Job::HistoryFetch {
                seq,
                targets,
                fallback_sources,
                timeout,
                t0,
                t1,
            })
            .is_err()
        {
            self.emit_history(HistoryView::error(
                Some((t0, t1)),
                "archive workers have stopped",
                None,
            ));
        }
    }

    pub(super) fn on_history_progress(
        &mut self,
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        progress: HistoryProgressView,
    ) {
        if seq != self.history_seq {
            return;
        }
        self.emit_history(HistoryView::loading(t0, t1, progress));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_history_fetch(
        &mut self,
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        traces: Result<Vec<Trace>, String>,
        fetched_stations: Vec<Station>,
        report: Option<HistoryReport>,
    ) {
        if seq != self.history_seq {
            return;
        }
        let decoded = match traces {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => {
                self.emit_history(HistoryView::error(
                    Some((t0, t1)),
                    "no waveform data available in this time range",
                    report,
                ));
                return;
            }
            Err(err) => {
                self.problem(format!("history fetch failed: {err}"));
                self.emit_history(HistoryView::error(Some((t0, t1)), err, report));
                return;
            }
        };

        // A fetch over the data held fills its gaps: its traces join the
        // files and the earlier fetches, and the picks stay. A window apart
        // from them starts over.
        let held = self.held_span_reaching(t0, t1);
        let span = match held {
            Some((s0, s1)) => (s0.min(t0), s1.max(t1)),
            None => {
                self.abandon_job();
                self.desk_spans.forget();
                self.store.clear();
                self.subscribed.clear();
                self.stations.clear();
                self.offline_files.clear();
                self.offline_traces = 0;
                self.session.clear_workspace();
                (t0, t1)
            }
        };
        self.take_fetched(decoded, fetched_stations, span, held.is_some());
        self.emit_history(HistoryView::ready(
            t0,
            t1,
            self.subscribed.clone(),
            self.offline_traces,
            held.is_some(),
            report,
        ));
        self.refresh_station_qc(true);
        if held.is_some() {
            self.emit_event();
            self.emit_frames();
            self.magnitudes_changed();
        } else {
            self.event_replaced();
        }
    }

    /// Puts fetched `traces` in the store as offline data over `span`, the
    /// whole offline span from now on, and `fetched_stations` in the shared
    /// registry, then rebuilds the stations. What the fetch learned reaches
    /// every engine (docs/STATE.md, "Station metadata"); what they learned fills the rest.
    /// `merged` (the data held stays): the stations already loaded go in
    /// without what the response store filled, which is filled again for
    /// the whole span. A history fetch and 加入全球測站 both end here.
    pub(super) fn take_fetched(
        &mut self,
        traces: Vec<Trace>,
        fetched_stations: Vec<Station>,
        span: (Epoch, Epoch),
        merged: bool,
    ) {
        self.offline_span = Some(span);
        let (rates, _) = self.ingest_traces(traces, (f64::INFINITY, f64::NEG_INFINITY));
        self.station_registry.record(&fetched_stations);
        let mut hints = fetched_stations;
        if merged {
            hints.extend(self.response_fills.stripped(&self.stations));
        }
        self.rebuild_offline_stations(hints, &rates, 0.5 * (span.0 + span.1));
    }

    /// The span of the offline data held when it overlaps or touches
    /// `[t0, t1]`: a fetch there fills its gaps instead of replacing it.
    fn held_span_reaching(&self, t0: Epoch, t1: Epoch) -> Option<(Epoch, Epoch)> {
        if !self.offline_mode || self.subscribed.is_empty() {
            return None;
        }
        self.offline_span.filter(|&(s0, s1)| s0 <= t1 && t0 <= s1)
    }

    /// Puts decoded traces in the store as offline data. Traces without
    /// samples, or with a non-finite start or rate, are skipped. Each kept
    /// trace is noted for the viewers, subscribes its channel and counts in
    /// `offline_traces`; the subscribed list ends sorted. Returns the first
    /// rate seen per channel and `span` widened to the kept traces.
    fn ingest_traces(
        &mut self,
        traces: Vec<Trace>,
        span: (Epoch, Epoch),
    ) -> (HashMap<Nslc, f64>, (Epoch, Epoch)) {
        let (mut min_t, mut max_t) = span;
        let mut rates: HashMap<Nslc, f64> = HashMap::new();
        let now = self.clock.now();
        for trace in traces {
            if trace.data.is_empty() || !trace.start.is_finite() || !trace.rate.is_finite() {
                continue;
            }
            let nslc = trace.nslc.clone();
            let t0 = trace.start;
            let t1 = trace.end_exclusive();
            if t0 < min_t {
                min_t = t0;
            }
            if t1 > max_t {
                max_t = t1;
            }
            self.viewports.note_samples(&nslc, t0, t1);
            self.helicorders.note_samples(&nslc, t0, t1);
            if let Entry::Vacant(first) = rates.entry(nslc) {
                self.subscribed.push(first.key().clone());
                first.insert(trace.rate);
            }
            self.store.insert_live(trace, now);
            self.offline_traces += 1;
        }
        // Kept until the window closes, and read a part at a time.
        on_import_threads(|| self.store.pack());
        sort_unique(&mut self.subscribed);
        self.monitor.counts = None;
        (rates, (min_t, max_t))
    }

    /// The stations of the subscribed channels, from `hints` and then what
    /// the engines learned (the shared registry), with responses from the
    /// response store at `mid`. Queues their 3-D tables and sends them.
    fn rebuild_offline_stations(
        &mut self,
        mut hints: Vec<Station>,
        rates: &HashMap<Nslc, f64>,
        mid: Epoch,
    ) {
        hints.extend(self.station_registry.stations_for(&self.subscribed));
        self.stations = build_offline_stations(&self.subscribed, rates, &hints, mid);
        self.response_fills = enrich_stations_from_response_db(&mut self.stations, mid);
        self.stations_pending = false;
        self.coverage_dirty = true;
        self.auto_queue_tables();
        self.emit_stations();
    }

    fn emit_history(&mut self, view: HistoryView) {
        self.emit(EngineEvent::HistoryState(view));
    }
}

/// The FDSN service a history fetch reads: its first FDSN target (a SeedLink
/// source's history goes to its paired FDSN), else its first fallback
/// source. `None` when it names none (wave servers only).
fn history_fdsn_endpoint(
    targets: &[HistoryFetchTarget],
    fallbacks: &[HistoryFallbackSource],
) -> Option<String> {
    targets
        .iter()
        .filter(|t| matches!(t.protocol, SourceProtocol::Fdsn | SourceProtocol::Seedlink))
        .filter(|t| !t.channels.is_empty())
        .map(|t| t.endpoint.trim())
        .chain(fallbacks.iter().map(|f| f.endpoint.trim()))
        .find(|endpoint| !endpoint.is_empty())
        .map(str::to_string)
}

impl HistoryView {
    /// A fetch that failed or was refused; `span` is `None` when the asked
    /// range was not a valid one.
    fn error(
        span: Option<(Epoch, Epoch)>,
        error: impl Into<String>,
        report: Option<HistoryReport>,
    ) -> Self {
        Self {
            state: "error".into(),
            t0: span.map(|(t0, _)| t0),
            t1: span.map(|(_, t1)| t1),
            channels: Vec::new(),
            traces: 0,
            error: Some(error.into()),
            progress: None,
            merged: false,
            report,
        }
    }

    fn loading(t0: Epoch, t1: Epoch, progress: HistoryProgressView) -> Self {
        Self {
            state: "loading".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels: Vec::new(),
            traces: 0,
            error: None,
            progress: Some(progress),
            merged: false,
            report: None,
        }
    }

    fn ready(
        t0: Epoch,
        t1: Epoch,
        channels: Vec<Nslc>,
        traces: usize,
        merged: bool,
        report: Option<HistoryReport>,
    ) -> Self {
        Self {
            state: "ready".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels,
            traces,
            error: None,
            progress: None,
            merged,
            report,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crossbeam_channel::{Receiver, unbounded};
    use qn_core::Phase;

    use crate::service::streams::tests::{random, random_streams};
    use crate::service::{EngineConfig, ManualClock};
    use crate::viewport::{DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportSpec};

    const T0: Epoch = 1_700_000_000.0;

    /// An actor with no worker threads or sources at `now`, and the far
    /// end of its job channel (dropped = the workers have stopped).
    fn actor(now: Epoch) -> (Actor, Receiver<EngineEvent>, Receiver<Job>) {
        let (events, rx) = unbounded();
        let (jobs, jobs_rx) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(now)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, rx, jobs_rx)
    }

    fn target(channels: Vec<Nslc>) -> HistoryFetchTarget {
        HistoryFetchTarget {
            id: "fdsn".into(),
            name: "FDSN".into(),
            protocol: SourceProtocol::Fdsn,
            endpoint: "http://127.0.0.1:9".into(),
            filter: String::new(),
            channels,
        }
    }

    fn nacb_z() -> Nslc {
        Nslc::new("TW", "NACB", "", "BHZ")
    }

    fn history_states(rx: &Receiver<EngineEvent>) -> Vec<HistoryView> {
        rx.try_iter()
            .filter_map(|event| match event {
                EngineEvent::HistoryState(view) => Some(view),
                _ => None,
            })
            .collect()
    }

    fn error_view(t0: Option<Epoch>, t1: Option<Epoch>, error: &str) -> HistoryView {
        HistoryView {
            state: "error".into(),
            t0,
            t1,
            channels: Vec::new(),
            traces: 0,
            error: Some(error.into()),
            progress: None,
            merged: false,
            report: None,
        }
    }

    /// The three refusals answer with one error state and change nothing:
    /// the engine stays live and no fetch is counted.
    #[test]
    fn history_preconditions_refuse_with_one_error_and_change_nothing() {
        let (mut actor, rx, jobs) = actor(T0);
        let one = || vec![target(vec![nacb_z()])];
        let cases = [
            (f64::NAN, T0, error_view(None, None, "invalid time range")),
            (T0, T0, error_view(None, None, "invalid time range")),
            (T0, T0 - 1.0, error_view(None, None, "invalid time range")),
            (
                T0,
                T0 + 6.0 * 3600.0 + 0.5,
                error_view(Some(T0), Some(T0 + 21_600.5), "time span exceeds 6 hours"),
            ),
        ];
        for (t0, t1, want) in cases {
            actor.fetch_history(t0, t1, one(), Vec::new());
            let events: Vec<EngineEvent> = rx.try_iter().collect();
            assert_eq!(events.len(), 1, "one notice for {t0}..{t1}");
            let EngineEvent::HistoryState(view) = &events[0] else {
                panic!("not a history state: {:?}", events[0]);
            };
            assert_eq!(view, &want);
        }
        for targets in [Vec::new(), vec![target(Vec::new()), target(Vec::new())]] {
            actor.fetch_history(T0, T0 + 60.0, targets, Vec::new());
            assert_eq!(
                history_states(&rx),
                vec![error_view(
                    Some(T0),
                    Some(T0 + 60.0),
                    "no stations selected"
                )]
            );
        }
        assert!(!actor.offline_mode, "a refusal leaves the engine live");
        assert_eq!(actor.history_seq, 0, "a refusal is no fetch");
        assert!(jobs.try_recv().is_err(), "a refusal sends no job");
    }

    /// A valid fetch goes offline, says `loading` (discovering), and sends
    /// the job; without workers it says why it stopped.
    #[test]
    fn history_fetch_loads_then_reports_stopped_workers() {
        let (mut actor, rx, jobs) = actor(T0);
        let loading = HistoryView {
            state: "loading".into(),
            t0: Some(T0),
            t1: Some(T0 + 60.0),
            channels: Vec::new(),
            traces: 0,
            error: None,
            progress: Some(HistoryProgressView {
                stage: "discovering".into(),
                done: 0,
                total: 0,
                elapsed_s: 0.0,
                eta_s: None,
            }),
            merged: false,
            report: None,
        };
        actor.fetch_history(T0, T0 + 60.0, vec![target(vec![nacb_z()])], Vec::new());
        assert!(actor.offline_mode);
        assert_eq!(actor.history_seq, 1);
        assert_eq!(actor.history_fdsn.as_deref(), Some("http://127.0.0.1:9"));
        assert_eq!(history_states(&rx), vec![loading.clone()]);
        let Ok(Job::HistoryFetch {
            seq,
            targets,
            t0,
            t1,
            timeout,
            ..
        }) = jobs.try_recv()
        else {
            panic!("no history job");
        };
        assert_eq!((seq, t0, t1), (1, T0, T0 + 60.0));
        assert_eq!(targets, vec![target(vec![nacb_z()])]);
        assert!(timeout >= Duration::from_secs(60));

        drop(jobs);
        actor.fetch_history(T0, T0 + 60.0, vec![target(vec![nacb_z()])], Vec::new());
        assert_eq!(actor.history_seq, 2);
        assert_eq!(
            history_states(&rx),
            vec![
                loading,
                error_view(Some(T0), Some(T0 + 60.0), "archive workers have stopped"),
            ]
        );
    }

    /// Progress and results of the current fetch reach the page; a stale
    /// fetch's are ignored. No data and a failure are errors carrying the
    /// report; data is `ready` after the stations and the data notice.
    /// A station answer still on its way when history is fetched is for a
    /// source that is gone: the stations stay those of the history.
    #[test]
    fn a_late_station_answer_leaves_the_history_alone() {
        use crate::service::stations_meta::tests::source;
        let (mut actor, rx, _jobs) = actor(T0);
        let live = Nslc::new("ZZ", "LIVE", "", "BHZ");
        actor.sources = vec![source("live", &[live], true)];
        actor.station_requests.entry(0).or_default().insert(1);
        actor.stations_pending = true;

        actor.fetch_history(T0, T0 + 60.0, vec![target(vec![nacb_z()])], Vec::new());
        // Nor does auto-pick wait for that answer, and no source is shown
        // as connected.
        assert!(!actor.stations_pending);
        let statuses = rx.try_iter().filter_map(|event| match event {
            EngineEvent::SourcesStatus(views) => Some(views.len()),
            _ => None,
        });
        assert_eq!(statuses.last(), Some(0));
        let trace = Trace::new(nacb_z(), T0, 100.0, vec![1.0; 6_000]);
        actor.on_history_fetch(1, T0, T0 + 60.0, Ok(vec![trace]), Vec::new(), None);
        let codes = |actor: &Actor| -> Vec<String> {
            actor.stations.iter().map(|s| s.id.sta.clone()).collect()
        };
        assert_eq!(codes(&actor), ["NACB"]);

        let late = Station::new("ZZ", "LIVE", 1.0, 2.0, 0.0);
        actor.on_stations(1, 0, Ok(vec![late]), true);
        assert_eq!(codes(&actor), ["NACB"]);
        assert_eq!(actor.subscribed, [nacb_z()]);
    }

    #[test]
    fn history_results_follow_the_current_fetch() {
        let (mut actor, rx, _jobs) = actor(T0);
        actor.fetch_history(T0, T0 + 60.0, vec![target(vec![nacb_z()])], Vec::new());
        let _ = rx.try_iter().count();
        let progress = HistoryProgressView {
            stage: "waveforms".into(),
            done: 2,
            total: 5,
            elapsed_s: 1.5,
            eta_s: Some(2.0),
        };
        actor.on_history_progress(0, T0, T0 + 60.0, progress.clone());
        actor.on_history_fetch(0, T0, T0 + 60.0, Ok(Vec::new()), Vec::new(), None);
        assert!(rx.try_iter().next().is_none(), "a stale fetch says nothing");

        actor.on_history_progress(1, T0, T0 + 60.0, progress.clone());
        assert_eq!(
            history_states(&rx),
            vec![HistoryView {
                state: "loading".into(),
                t0: Some(T0),
                t1: Some(T0 + 60.0),
                channels: Vec::new(),
                traces: 0,
                error: None,
                progress: Some(progress),
                merged: false,
                report: None,
            }]
        );

        let report = HistoryReport {
            requested: 1,
            missing: 1,
            ..HistoryReport::default()
        };
        actor.on_history_fetch(
            1,
            T0,
            T0 + 60.0,
            Ok(Vec::new()),
            Vec::new(),
            Some(report.clone()),
        );
        let mut empty = error_view(
            Some(T0),
            Some(T0 + 60.0),
            "no waveform data available in this time range",
        );
        empty.report = Some(report.clone());
        assert_eq!(history_states(&rx), vec![empty]);

        actor.on_history_fetch(
            1,
            T0,
            T0 + 60.0,
            Err("boom".into()),
            Vec::new(),
            Some(report.clone()),
        );
        let events: Vec<EngineEvent> = rx.try_iter().collect();
        assert!(
            matches!(&events[0], EngineEvent::Problem { message } if message == "history fetch failed: boom")
        );
        let mut failed = error_view(Some(T0), Some(T0 + 60.0), "boom");
        failed.report = Some(report.clone());
        assert!(
            matches!(&events[1], EngineEvent::HistoryState(view) if *view == failed),
            "{events:?}"
        );

        let nacb_n = Nslc::new("TW", "NACB", "", "BHN");
        actor.session.place(nacb_z(), Phase::P, T0 + 10.0);
        let traces = vec![
            Trace::new(nacb_z(), T0, 1.0, vec![1.0; 60]),
            Trace::new(nacb_n.clone(), T0 + 5.0, 1.0, vec![2.0; 30]),
            Trace::new(nacb_n.clone(), T0 + 40.0, 1.0, Vec::new()),
        ];
        actor.on_history_fetch(
            1,
            T0,
            T0 + 60.0,
            Ok(traces),
            Vec::new(),
            Some(report.clone()),
        );
        let events: Vec<EngineEvent> = rx.try_iter().collect();
        let kinds = kinds(&events);
        let stations = position(&kinds, "stations");
        let ready = position(&kinds, "history");
        assert!(stations < ready, "{kinds:?}");
        let EngineEvent::HistoryState(view) = &events[ready] else {
            unreachable!();
        };
        assert_eq!(
            view,
            &HistoryView {
                state: "ready".into(),
                t0: Some(T0),
                t1: Some(T0 + 60.0),
                channels: vec![nacb_n, nacb_z()],
                traces: 2,
                error: None,
                progress: None,
                merged: false,
                report: Some(report),
            }
        );
        assert_eq!(actor.offline_span, Some((T0, T0 + 60.0)));
        assert!(actor.session.workspace().picks().is_empty(), "a new window");
    }

    /// A fetch whose window overlaps or touches the data held fills its
    /// gaps: the files' traces and the picks stay, the span grows to cover
    /// both, and the ready state says it merged. A window apart from the
    /// data replaces it.
    #[test]
    fn history_fetch_over_the_held_data_fills_its_gaps() {
        let dir = temp_dir("fill");
        let file = dir.join("a.mseed");
        write_mseed(&file, &[Trace::new(nacb_z(), T0, 1.0, vec![1.0; 60])]);
        let (mut actor, rx, _jobs) = actor(T0 + 3_600.0);
        actor.load_mseed(vec![file], false);
        actor.session.place(nacb_z(), Phase::P, T0 + 10.0);
        let _ = rx.try_iter().count();

        let yulb = Nslc::new("TW", "YULB", "", "BHZ");
        // The last state of a fetch: the one after `loading`.
        let finished =
            |rx: &Receiver<EngineEvent>| history_states(rx).pop().expect("a history state");
        let fetch = |actor: &mut Actor, t0: Epoch, t1: Epoch, traces: Vec<Trace>| {
            actor.fetch_history(t0, t1, vec![target(vec![yulb.clone()])], Vec::new());
            let seq = actor.history_seq;
            actor.on_history_fetch(seq, t0, t1, Ok(traces), Vec::new(), None);
        };

        // Touching the files' end, and reaching past it.
        fetch(
            &mut actor,
            T0 + 60.0,
            T0 + 120.0,
            vec![
                Trace::new(yulb.clone(), T0 + 60.0, 1.0, vec![3.0; 60]),
                Trace::new(nacb_z(), T0 + 60.0, 1.0, vec![2.0; 60]),
            ],
        );
        let view = finished(&rx);
        assert!(view.merged, "{view:?}");
        assert_eq!(view.channels, vec![nacb_z(), yulb.clone()]);
        assert_eq!(view.traces, 3, "the file's trace counts too");
        assert_eq!(actor.offline_span, Some((T0, T0 + 120.0)));
        assert_eq!(actor.offline_files, vec!["a.mseed".to_string()]);
        assert_eq!(actor.session.workspace().picks().len(), 1, "picks stay");
        let ids: Vec<String> = actor.stations.iter().map(|s| s.id.to_string()).collect();
        assert_eq!(ids, vec!["TW.NACB".to_string(), "TW.YULB".to_string()]);
        let held = actor.store.buffer(&nacb_z()).expect("NACB held");
        assert_eq!(held.total_samples(), 120, "the file and the fetch join");
        assert!(held.gaps().is_empty(), "{:?}", held.gaps());

        // A window apart from the data starts over.
        let later = T0 + 1_800.0;
        fetch(
            &mut actor,
            later,
            later + 60.0,
            vec![Trace::new(yulb.clone(), later, 1.0, vec![4.0; 60])],
        );
        let view = finished(&rx);
        assert!(!view.merged);
        assert_eq!(view.channels, vec![yulb]);
        assert_eq!(view.traces, 1);
        assert_eq!(actor.offline_span, Some((later, later + 60.0)));
        assert!(actor.offline_files.is_empty());
        assert!(actor.session.workspace().picks().is_empty(), "a new window");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn kinds(events: &[EngineEvent]) -> Vec<&'static str> {
        events
            .iter()
            .map(|event| match event {
                EngineEvent::StationsUpdated { .. } => "stations",
                EngineEvent::HistoryState(_) => "history",
                EngineEvent::MseedLoaded(_) => "loaded",
                _ => "other",
            })
            .collect()
    }

    fn position(kinds: &[&str], kind: &str) -> usize {
        let mut found = kinds.iter().enumerate().filter(|(_, k)| **k == kind);
        let (index, _) = found
            .next()
            .unwrap_or_else(|| panic!("no {kind}: {kinds:?}"));
        assert!(found.next().is_none(), "two {kind}: {kinds:?}");
        index
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-engine-offline-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_mseed(path: &std::path::Path, traces: &[Trace]) {
        let bytes =
            qn_mseed::write_traces(traces, qn_mseed::Encoding::Float32, 512).expect("miniSEED");
        std::fs::write(path, bytes).expect("write miniSEED");
    }

    fn loaded(events: &[EngineEvent]) -> MseedLoadedView {
        events
            .iter()
            .find_map(|event| match event {
                EngineEvent::MseedLoaded(view) => Some(view.clone()),
                _ => None,
            })
            .expect("a loaded notice")
    }

    /// Each channel is listed once, in order, whatever was listed before,
    /// with the rate of its first trace that is kept.
    #[test]
    fn random_traces_list_their_channels_once() {
        let mut rand = random(6);
        for round in 0..100 {
            let (mut actor, _events, _jobs) = actor(T0);
            let mut listed: Vec<Nslc> = Vec::new();
            for _ in 0..2 {
                let traces: Vec<Trace> = random_streams(&mut rand, round % 25)
                    .into_iter()
                    .map(|nslc| {
                        let start = if rand(6) == 0 { f64::NAN } else { T0 - 60.0 };
                        Trace::new(nslc, start, (1 + rand(3)) as f64, vec![1.0; rand(4)])
                    })
                    .collect();
                let mut first: HashMap<Nslc, f64> = HashMap::new();
                for trace in &traces {
                    if !trace.data.is_empty() && trace.start.is_finite() {
                        first.entry(trace.nslc.clone()).or_insert(trace.rate);
                    }
                }
                let (rates, _) = actor.ingest_traces(traces, (T0, T0));
                listed.extend(first.keys().cloned());
                sort_unique(&mut listed);
                assert_eq!(rates, first);
                assert_eq!(actor.subscribed, listed);
            }
        }
    }

    /// Imported counts are kept packed, and stay so when they are drawn, cut
    /// and analysed.
    #[test]
    fn imported_waveforms_stay_packed() {
        let dir = temp_dir("packed");
        let file = dir.join("a.mseed");
        let traces = ["BHZ", "BHN", "BHE"].map(|cha| {
            let samples = (0..60_000).map(|i| ((i * 7919) % 2003) as f32 - 900.0);
            Trace::new(
                Nslc::new("TW", "NACB", "", cha),
                T0,
                100.0,
                samples.collect(),
            )
        });
        write_mseed(&file, &traces);
        let (mut actor, rx, _jobs) = actor(T0 + 3_600.0);
        actor.load_mseed(vec![file], false);
        let kept = |actor: &Actor| -> usize {
            let buffers = actor.store.buffers();
            buffers.map(|buffer| buffer.buffer_bytes().0).sum()
        };
        let bytes = kept(&actor);
        assert!(bytes < 3 * 60_000 * 2, "{bytes}");

        for (id, kind, filter) in [
            ("wave", RowKind::Wave, r#"{"kind":"none"}"#),
            (
                "filtered",
                RowKind::Wave,
                r#"{"kind":"highpass","low_hz":2.0}"#,
            ),
            ("spectrogram", RowKind::Spectrogram, r#"{"kind":"none"}"#),
            ("spectra", RowKind::Spectra, r#"{"kind":"none"}"#),
            ("motion", RowKind::ParticleMotion, r#"{"kind":"none"}"#),
        ] {
            for (t0, t1) in [(T0, T0 + 600.0), (T0 + 100.0, T0 + 103.0)] {
                assert!(actor.viewports.set(ViewportSpec {
                    id: id.into(),
                    rows: vec![RowSpec::new(nacb_z(), kind)],
                    window: TimeWindow::Fixed { t0, t1 },
                    px_width: 800.0,
                    display: DisplayOptions {
                        filter: serde_json::from_str(filter).unwrap(),
                        ..DisplayOptions::default()
                    },
                }));
                actor.emit_frames();
            }
        }
        let frames = rx.try_iter();
        let frames = frames.filter(|event| matches!(event, EngineEvent::Frame(_)));
        assert!(frames.count() >= 5);
        actor.refresh_station_qc(true);
        let cut = actor.store.extract(&nacb_z(), T0 + 5.0, T0 + 590.0);
        assert_eq!(cut[0].data[..], traces[0].data[500..=59_000]);
        assert_eq!(kept(&actor), bytes);
    }

    /// A pick keeps the common threads busy for many seconds. An import does
    /// not wait for it: it may be the very thing that cancels the pick.
    #[test]
    fn an_import_does_not_wait_for_a_running_pick() {
        let dir = temp_dir("busy");
        let file = dir.join("a.mseed");
        let traces = ["BHZ", "BHN", "BHE"].map(|cha| {
            let nslc = Nslc::new("TW", "NACB", "", cha);
            Trace::new(nslc, T0, 100.0, vec![5.0; 6_000])
        });
        write_mseed(&file, &traces);
        let (mut actor, _rx, _jobs) = actor(T0 + 3_600.0);

        // Every common thread is busy until the import is over, or this long.
        let limit = Duration::from_secs(20);
        let (busy, held) = crossbeam_channel::unbounded();
        let (done, over) = crossbeam_channel::bounded::<()>(0);
        rayon::spawn_broadcast(move |_| {
            let _ = busy.send(());
            let _ = over.recv_timeout(limit);
        });
        for _ in 0..rayon::current_num_threads() {
            held.recv_timeout(limit).expect("the threads are free soon");
        }
        let start = std::time::Instant::now();
        actor.load_mseed(vec![file], false);
        let took = start.elapsed();
        drop(done);
        assert_eq!(actor.offline_traces, 3);
        assert!(took < limit / 2, "{took:?}");
    }

    /// `append` adds the files to those loaded: the channels, the span and
    /// the trace count grow, and the picks stay. Without it the new files
    /// replace everything.
    #[test]
    fn load_mseed_append_adds_to_the_loaded_files() {
        let dir = temp_dir("append");
        let a = dir.join("a.mseed");
        let b = dir.join("b.mseed");
        let nacb_n = Nslc::new("TW", "NACB", "", "BHN");
        let yulb = Nslc::new("TW", "YULB", "", "BHZ");
        write_mseed(&a, &[Trace::new(nacb_z(), T0, 1.0, vec![1.0; 60])]);
        write_mseed(
            &b,
            &[
                Trace::new(nacb_n.clone(), T0 + 30.0, 1.0, vec![2.0; 90]),
                Trace::new(yulb.clone(), T0 + 100.0, 1.0, vec![3.0; 60]),
            ],
        );
        let (mut actor, rx, _jobs) = actor(T0 + 3_600.0);

        actor.load_mseed(Vec::new(), false);
        assert!(rx.try_iter().next().is_none(), "no paths: nothing happens");
        assert!(!actor.offline_mode);

        actor.load_mseed(vec![a.clone()], false);
        let events: Vec<EngineEvent> = rx.try_iter().collect();
        assert_eq!(
            loaded(&events),
            MseedLoadedView {
                files: vec!["a.mseed".into()],
                channels: vec![nacb_z()],
                t0: T0,
                t1: T0 + 60.0,
                traces: 1,
            }
        );
        actor.session.place(nacb_z(), Phase::P, T0 + 10.0);

        actor.load_mseed(vec![b.clone()], true);
        let events: Vec<EngineEvent> = rx.try_iter().collect();
        let kinds = kinds(&events);
        let stations = position(&kinds, "stations");
        let done = position(&kinds, "loaded");
        assert!(stations < done, "{kinds:?}");
        let EngineEvent::StationsUpdated { stations } = &events[stations] else {
            unreachable!();
        };
        let ids: Vec<String> = stations.iter().map(|s| s.id.to_string()).collect();
        assert_eq!(ids, vec!["TW.NACB".to_string(), "TW.YULB".to_string()]);
        assert_eq!(
            loaded(&events),
            MseedLoadedView {
                files: vec!["a.mseed".into(), "b.mseed".into()],
                channels: vec![nacb_n.clone(), nacb_z(), yulb.clone()],
                t0: T0,
                t1: T0 + 160.0,
                traces: 3,
            }
        );
        assert_eq!(actor.offline_span, Some((T0, T0 + 160.0)));
        assert_eq!(actor.session.workspace().picks().len(), 1, "picks stay");

        // The same file again is not listed twice, but its traces count.
        actor.load_mseed(vec![b.clone()], true);
        let again = loaded(&rx.try_iter().collect::<Vec<_>>());
        assert_eq!(
            again.files,
            vec!["a.mseed".to_string(), "b.mseed".to_string()]
        );
        assert_eq!(again.traces, 5);

        actor.history_fdsn = Some("http://127.0.0.1:9".into());
        actor.load_mseed(vec![a], false);
        assert_eq!(actor.history_fdsn, None, "files alone name no service");
        let events: Vec<EngineEvent> = rx.try_iter().collect();
        assert_eq!(
            loaded(&events),
            MseedLoadedView {
                files: vec!["a.mseed".into()],
                channels: vec![nacb_z()],
                t0: T0,
                t1: T0 + 60.0,
                traces: 1,
            }
        );
        assert!(actor.session.workspace().picks().is_empty(), "replaced");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A history fetch's station service: its first FDSN or SeedLink target
    /// with channels, else its first fallback; a wave server is none.
    #[test]
    fn the_history_fdsn_endpoint_is_the_first_fdsn_target_else_a_fallback() {
        let fallback = HistoryFallbackSource {
            id: "es".into(),
            name: "EarthScope".into(),
            endpoint: " https://service.earthscope.org ".into(),
        };
        let wave = HistoryFetchTarget {
            protocol: SourceProtocol::Winston,
            endpoint: "wave.example:16022".into(),
            ..target(vec![nacb_z()])
        };
        let empty = HistoryFetchTarget {
            endpoint: "http://empty.example".into(),
            ..target(Vec::new())
        };
        let seedlink = HistoryFetchTarget {
            protocol: SourceProtocol::Seedlink,
            endpoint: "http://paired.example".into(),
            ..target(vec![nacb_z()])
        };
        assert_eq!(
            history_fdsn_endpoint(
                &[
                    wave.clone(),
                    empty.clone(),
                    seedlink,
                    target(vec![nacb_z()])
                ],
                std::slice::from_ref(&fallback),
            )
            .as_deref(),
            Some("http://paired.example")
        );
        assert_eq!(
            history_fdsn_endpoint(&[wave.clone(), empty], std::slice::from_ref(&fallback))
                .as_deref(),
            Some("https://service.earthscope.org")
        );
        assert_eq!(history_fdsn_endpoint(&[wave], &[]), None);
        assert_eq!(history_fdsn_endpoint(&[], &[]), None);
    }
}
