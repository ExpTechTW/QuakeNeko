//! Offline data: loading miniSEED files and fetching history windows.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use qn_core::{Epoch, Nslc, Station, Trace};

use crate::history::{HistoryFallbackSource, HistoryReport};
use crate::sources::{SourceProtocol, earthscope_source};
use crate::stations::{build_offline_stations, enrich_stations_from_response_db};

use super::Actor;
use super::api::{EngineEvent, HistoryProgressView, HistoryView, MseedLoadedView};
use super::history_probe::HistoryFetchTarget;
use super::jobs::Job;
use super::streams::sort_unique;

impl Actor {
    pub(super) fn load_mseed(&mut self, paths: Vec<PathBuf>, append: bool) {
        if paths.is_empty() {
            return;
        }
        self.stop_all_links();
        self.sources.clear();
        self.offline_mode = true;
        self.store.set_offline(true);
        self.store.set_live(Vec::<Nslc>::new());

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
            match std::fs::read(path) {
                Ok(bytes) => match crate::waveform_io::read_waveform_file(path, &bytes) {
                    Ok(loaded) if !loaded.traces.is_empty() => {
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
            self.store.clear();
            self.subscribed.clear();
            self.stations.clear();
            self.offline_files.clear();
            self.offline_span = None;
            self.offline_traces = 0;
            self.session.clear_workspace();
        }

        let mut min_t = self.offline_span.map_or(f64::INFINITY, |(t0, _)| t0);
        let mut max_t = self.offline_span.map_or(f64::NEG_INFINITY, |(_, t1)| t1);
        let mut rates: HashMap<Nslc, f64> = HashMap::new();
        let now = self.clock.now();
        for trace in decoded {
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
            rates.entry(nslc.clone()).or_insert(trace.rate);
            self.viewports.note_samples(&nslc, t0, t1);
            self.helicorders.note_samples(&nslc, t0, t1);
            self.store.insert_live(trace, now);
            self.dirty.insert(nslc.clone());
            if !self.subscribed.contains(&nslc) {
                self.subscribed.push(nslc);
            }
            self.offline_traces += 1;
        }
        sort_unique(&mut self.subscribed);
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
        hints.extend(self.station_registry.stations_for(&self.subscribed));
        self.stations = build_offline_stations(&self.subscribed, &rates, &hints);
        self.response_fills =
            enrich_stations_from_response_db(&mut self.stations, 0.5 * (min_t + max_t));
        self.stations_pending = false;
        self.coverage_dirty = true;
        self.auto_queue_tables();

        self.emit(EngineEvent::StationsUpdated {
            stations: self.stations.clone(),
        });
        let nslcs: Vec<Nslc> = self.dirty.iter().cloned().collect();
        let version = nslcs
            .iter()
            .filter_map(|n| self.store.buffer(n).map(qn_core::TraceBuffer::version))
            .max()
            .unwrap_or(0);
        self.dirty.clear();
        if !nslcs.is_empty() {
            self.emit(EngineEvent::DataChanged { nslcs, version });
        }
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
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fetch_history(
        &mut self,
        fdsn_url: Option<String>,
        protocol: Option<SourceProtocol>,
        filter: Option<String>,
        t0: Epoch,
        t1: Epoch,
        channels: Vec<Nslc>,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
    ) {
        const HISTORY_MAX_S: f64 = 6.0 * 3600.0;

        if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: None,
                t1: None,
                channels: Vec::new(),
                traces: 0,
                error: Some("invalid time range".into()),
                progress: None,
                report: None,
            }));
            return;
        }
        if t1 - t0 > HISTORY_MAX_S {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: Some(t0),
                t1: Some(t1),
                channels: Vec::new(),
                traces: 0,
                error: Some("time span exceeds 6 hours".into()),
                progress: None,
                report: None,
            }));
            return;
        }
        if !targets.is_empty() && targets.iter().all(|target| target.channels.is_empty()) {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: Some(t0),
                t1: Some(t1),
                channels: Vec::new(),
                traces: 0,
                error: Some("no stations selected".into()),
                progress: None,
                report: None,
            }));
            return;
        }

        self.stop_all_links();
        self.offline_mode = true;
        self.store.set_offline(true);
        self.store.set_live(Vec::<Nslc>::new());
        self.abandon_job();

        let resolved_targets = if !targets.is_empty() {
            targets
        } else {
            let protocol = protocol.unwrap_or(SourceProtocol::Fdsn);
            let endpoint = fdsn_url
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| earthscope_source().fdsn);
            let filter = filter.unwrap_or_default();
            vec![HistoryFetchTarget {
                protocol,
                endpoint,
                filter,
                channels,
                ..HistoryFetchTarget::default()
            }]
        };
        let timeout = self.cfg.fdsn_timeout.max(Duration::from_secs(60));

        self.history_seq = self.history_seq.wrapping_add(1);
        let seq = self.history_seq;
        self.emit(EngineEvent::HistoryState(HistoryView {
            state: "loading".into(),
            t0: Some(t0),
            t1: Some(t1),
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
            report: None,
        }));
        if self
            .jobs
            .send(Job::HistoryFetch {
                seq,
                targets: resolved_targets,
                fallback_sources,
                timeout,
                t0,
                t1,
            })
            .is_err()
        {
            self.emit(EngineEvent::HistoryState(HistoryView {
                state: "error".into(),
                t0: Some(t0),
                t1: Some(t1),
                channels: Vec::new(),
                traces: 0,
                error: Some("archive workers have stopped".into()),
                progress: None,
                report: None,
            }));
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
        self.emit(EngineEvent::HistoryState(HistoryView {
            state: "loading".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels: Vec::new(),
            traces: 0,
            error: None,
            progress: Some(progress),
            report: None,
        }));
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
                self.emit(EngineEvent::HistoryState(HistoryView {
                    state: "error".into(),
                    t0: Some(t0),
                    t1: Some(t1),
                    channels: Vec::new(),
                    traces: 0,
                    error: Some("no waveform data available in this time range".into()),
                    progress: None,
                    report,
                }));
                return;
            }
            Err(err) => {
                self.problem(format!("history fetch failed: {err}"));
                self.emit(EngineEvent::HistoryState(HistoryView {
                    state: "error".into(),
                    t0: Some(t0),
                    t1: Some(t1),
                    channels: Vec::new(),
                    traces: 0,
                    error: Some(err),
                    progress: None,
                    report,
                }));
                return;
            }
        };

        self.abandon_job();
        self.store.clear();
        self.subscribed.clear();
        self.stations.clear();
        self.offline_files.clear();
        self.offline_span = Some((t0, t1));
        self.offline_traces = 0;
        self.session.clear_workspace();

        let now = self.clock.now();
        let mut rates: HashMap<Nslc, f64> = HashMap::new();
        for trace in decoded {
            if trace.data.is_empty() || !trace.start.is_finite() || !trace.rate.is_finite() {
                continue;
            }
            let nslc = trace.nslc.clone();
            let s0 = trace.start;
            let s1 = trace.end_exclusive();
            rates.entry(nslc.clone()).or_insert(trace.rate);
            self.viewports.note_samples(&nslc, s0, s1);
            self.helicorders.note_samples(&nslc, s0, s1);
            self.store.insert_live(trace, now);
            self.dirty.insert(nslc.clone());
            if !self.subscribed.contains(&nslc) {
                self.subscribed.push(nslc);
            }
            self.offline_traces += 1;
        }
        sort_unique(&mut self.subscribed);

        // What the fetch learned reaches every engine (docs/STATE.md D20);
        // what they learned fills the rest.
        self.station_registry.record(&fetched_stations);
        let mut hints = fetched_stations;
        hints.extend(self.station_registry.stations_for(&self.subscribed));
        self.stations = build_offline_stations(&self.subscribed, &rates, &hints);
        self.response_fills = enrich_stations_from_response_db(&mut self.stations, 0.5 * (t0 + t1));
        self.stations_pending = false;
        self.coverage_dirty = true;
        self.auto_queue_tables();

        self.emit(EngineEvent::StationsUpdated {
            stations: self.stations.clone(),
        });
        let nslcs: Vec<Nslc> = self.dirty.iter().cloned().collect();
        let version = nslcs
            .iter()
            .filter_map(|n| self.store.buffer(n).map(qn_core::TraceBuffer::version))
            .max()
            .unwrap_or(0);
        self.dirty.clear();
        if !nslcs.is_empty() {
            self.emit(EngineEvent::DataChanged { nslcs, version });
        }
        self.emit(EngineEvent::HistoryState(HistoryView {
            state: "ready".into(),
            t0: Some(t0),
            t1: Some(t1),
            channels: self.subscribed.clone(),
            traces: self.offline_traces,
            error: None,
            progress: None,
            report,
        }));
        self.refresh_station_qc(true);
        self.event_replaced();
    }
}
