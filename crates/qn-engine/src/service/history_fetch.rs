//! History waveform and response fetches, run off the actor thread.

use std::cmp::Ordering::Equal;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use qn_core::{ChannelInfo, Epoch, Nslc, Station, StationId, Trace};
use qn_net::{
    DataRequest, FdsnClient, StationQuery, StreamFilter, WaveServerClient, WaveServerError,
    WaveServerSession,
};

use crate::history::{
    Answer, Answers, HistoryAttempt, HistoryFallbackSource, HistoryReport, Ledger, SourceKey,
};
use crate::sources::SourceProtocol;
use crate::stations::same_epoch;

use super::discovery::{STATION_QUERY_CHANNELS, is_velocity, menu_streams, now_unix_secs};
use super::history_probe::{HistoryFetchTarget, history_fdsn_queries, scoped_map};
use super::history_progress::HistoryProgressTracker;
use super::source_test::validate_http_base_url;
use super::streams::{ask_stations, sort_unique, station_queries_for, taiwan_fallback_streams};

/// What one history source returned: traces, station metadata, and one
/// attempt per station it was asked for, in code order.
struct TargetFetch {
    traces: Result<Vec<Trace>, String>,
    stations: Vec<Station>,
    attempts: Vec<(StationId, HistoryAttempt)>,
}

/// The id a history source goes by in log lines: its page id, else its
/// endpoint without credentials.
fn history_source_label(target: &HistoryFetchTarget) -> String {
    if target.id.trim().is_empty() {
        crate::history::redact_url(&target.endpoint)
    } else {
        target.id.trim().to_string()
    }
}

fn fetch_one_history_target(
    target_idx: usize,
    target: &HistoryFetchTarget,
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> TargetFetch {
    let mut answers = Answers::default();
    let (traces, stations) =
        fetch_history_waveforms(target_idx, target, timeout, t0, t1, tracker, &mut answers);
    let with_samples = match &traces {
        Ok(list) => crate::history::stations_with_samples(list, t0, t1),
        Err(_) => BTreeSet::new(),
    };
    let early_error = traces.as_ref().err().map(String::as_str);
    let requested: BTreeSet<StationId> = target.channels.iter().map(Nslc::station_id).collect();
    let label = history_source_label(target);
    let name = if target.name.trim().is_empty() {
        label.as_str()
    } else {
        target.name.trim()
    };
    let attempts = requested
        .into_iter()
        .map(|sid| {
            let attempt = answers.attempt(
                &sid,
                with_samples.contains(&sid),
                (&label, name),
                early_error,
            );
            (sid, attempt)
        })
        .collect();
    TargetFetch {
        traces,
        stations,
        attempts,
    }
}

/// Fetches one source's waveforms for a history window and notes in
/// `answers` what each requested station got.
fn fetch_history_waveforms(
    target_idx: usize,
    target: &HistoryFetchTarget,
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
    answers: &mut Answers,
) -> (Result<Vec<Trace>, String>, Vec<Station>) {
    const HISTORY_MARGIN_S: f64 = 30.0;
    const FDSN_DATASELECT_CHUNK: usize = 6;
    const FDSN_DATASELECT_CONCURRENCY: usize = 4;

    let endpoint = target.endpoint.trim();
    if endpoint.is_empty() {
        return (Err("empty history source endpoint".into()), Vec::new());
    }
    let source = history_source_label(target);
    let sf = StreamFilter::parse(&target.filter);
    match target.protocol {
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            let client = WaveServerClient::new(endpoint).with_timeout(timeout);
            // One session for the whole history fetch: MENU, every
            // GETSCNLRAW, and Winston metadata. A failed request poisons
            // the session; it is dropped and the next request opens a
            // fresh session (never retried).
            let mut session: Option<WaveServerSession> = None;
            let list = if !target.channels.is_empty() {
                target.channels.clone()
            } else if session.is_none() {
                session = WaveServerSession::new(&client).ok();
                match session.as_mut() {
                    Some(s) => match s.menu() {
                        Ok(entries) => menu_streams(entries, &sf, 60),
                        Err(_) => {
                            session = None;
                            sf.exact_nslcs()
                        }
                    },
                    None => sf.exact_nslcs(),
                }
            } else {
                match session.as_mut() {
                    Some(s) => match s.menu() {
                        Ok(entries) => menu_streams(entries, &sf, 60),
                        Err(_) => {
                            session = None;
                            sf.exact_nslcs()
                        }
                    },
                    None => sf.exact_nslcs(),
                }
            };
            if let Some(tr) = tracker {
                tr.add_work(target_idx, "waveforms", list.len() as u32);
            }
            let mut all = Vec::new();
            let mut last_err = None;
            for n in &list {
                if session.is_none() {
                    session = WaveServerSession::new(&client).ok();
                }
                let res = match session.as_mut() {
                    Some(s) => s.get_raw(n, t0 - HISTORY_MARGIN_S, t1 + HISTORY_MARGIN_S),
                    None => Err(WaveServerError::Protocol("session unavailable".into())),
                };
                match res {
                    Ok(mut traces) => {
                        all.append(&mut traces);
                        answers.note(n.station_id(), Answer::Status(200));
                    }
                    Err(err) => {
                        log::warn!(
                            "history: source {source}: wave server request for {n} failed: {err}"
                        );
                        answers.note(n.station_id(), Answer::from_text(&err.to_string()));
                        last_err = Some(err.to_string());
                        session = None;
                    }
                }
                if let Some(tr) = tracker {
                    tr.advance(target_idx, "waveforms", 1);
                }
            }
            let traces = if all.is_empty() {
                match last_err {
                    Some(err) => Err(err),
                    None => Ok(all),
                }
            } else {
                Ok(all)
            };
            let stations = if target.protocol == SourceProtocol::Winston {
                if session.is_none() {
                    session = WaveServerSession::new(&client).ok();
                }
                match session.as_mut() {
                    Some(s) => s.winston_channels().unwrap_or_default(),
                    None => Vec::new(),
                }
            } else {
                Vec::new()
            };
            (traces, stations)
        }
        SourceProtocol::Fdsn | SourceProtocol::Seedlink => {
            if let Err(err) = validate_http_base_url(endpoint) {
                return (Err(err), Vec::new());
            }
            let client = FdsnClient::new_with_timeout(endpoint, timeout);
            let mut stations = Vec::new();
            let list = if !target.channels.is_empty() {
                let mut concrete = Vec::new();
                let mut wildcards: Vec<StationId> = Vec::new();
                for n in &target.channels {
                    if n.cha == "*" || n.cha.contains('*') || n.cha.contains('?') {
                        let sid = n.station_id();
                        if !wildcards.contains(&sid) {
                            wildcards.push(sid);
                        }
                    } else {
                        concrete.push(n.clone());
                    }
                }
                if !wildcards.is_empty() {
                    let span = (t0 - HISTORY_MARGIN_S, t1 + HISTORY_MARGIN_S);
                    let mut found = Vec::new();
                    let mut failed: HashMap<StationId, qn_net::FdsnError> = HashMap::new();
                    let mut reached = false;
                    // Set when the first batch found no server: the others
                    // would each wait for the same timeouts.
                    let mut down = None;
                    for batch in wildcard_batches(&wildcards) {
                        // The last lookup error stands only when no later
                        // lookup of the batch answered.
                        let mut lookup_err = down.clone();
                        for window in [Some(span), None] {
                            if down.is_some() {
                                break;
                            }
                            let q = wildcard_query(&batch, window);
                            match client.stations(&q) {
                                Ok(stations) => {
                                    reached = true;
                                    lookup_err = None;
                                    if !stations.is_empty() {
                                        found.extend(stations);
                                        break;
                                    }
                                }
                                Err(err) => {
                                    log::warn!(
                                        "history: source {source}: GET {} failed for {}: {err}",
                                        crate::history::redact_url(&client.station_url(
                                            &q,
                                            qn_net::Level::Channel,
                                            "text"
                                        )),
                                        crate::history::station_list(&batch),
                                    );
                                    reached |= !matches!(err, qn_net::FdsnError::Transport(_));
                                    lookup_err = Some(err);
                                }
                            }
                        }
                        if let Some(err) = lookup_err {
                            if !reached {
                                down = Some(err.clone());
                            }
                            failed.extend(batch.into_iter().map(|sid| (sid, err.clone())));
                        }
                    }
                    let active = keep_window_epochs(found, t0, t1);
                    for sid in &wildcards {
                        let mut resolved = false;
                        for st in active.iter().filter(|st| st.id == *sid) {
                            for ch in &st.channels {
                                concrete.push(Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha));
                                resolved = true;
                            }
                        }
                        if !resolved {
                            let answer = match failed.get(sid) {
                                Some(err) => Answer::from_fdsn(err),
                                None => Answer::NoChannels,
                            };
                            answers.note(sid.clone(), answer);
                        }
                    }
                    stations.extend(active);
                }
                sort_unique(&mut concrete);
                concrete
            } else {
                let mut discovered = Vec::new();
                let now = now_unix_secs() as f64;
                let queries = history_fdsn_queries(endpoint, &sf, now);
                for q in queries {
                    if let Ok(found) = client.stations(&q) {
                        let active = keep_window_epochs(found, t0, t1);
                        for st in &active {
                            for ch in &st.channels {
                                let n = Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha);
                                if sf.is_empty() || sf.matches(&n) {
                                    discovered.push(n);
                                }
                            }
                        }
                        stations.extend(active);
                    }
                }
                if discovered.is_empty() {
                    discovered = if !sf.is_empty() {
                        sf.exact_nslcs()
                    } else {
                        taiwan_fallback_streams()
                    };
                }
                sort_unique(&mut discovered);
                // Seismometers first: the accelerometers of a few stations
                // must not take the places of other stations.
                discovered.sort_by_key(|n| !is_velocity(&n.cha));
                discovered.truncate(120);
                discovered.sort();
                discovered
            };
            let reqs: Vec<DataRequest> = list
                .iter()
                .map(|n| DataRequest::from_nslc(n, t0 - HISTORY_MARGIN_S, t1 + HISTORY_MARGIN_S))
                .collect();
            if let Some(tr) = tracker {
                tr.add_work(target_idx, "waveforms", reqs.len() as u32);
            }
            let chunks: Vec<&[DataRequest]> = reqs.chunks(FDSN_DATASELECT_CHUNK).collect();
            let workers = chunks.len().clamp(1, FDSN_DATASELECT_CONCURRENCY);
            let mut all_traces = Vec::new();
            let mut last_err = None;
            if workers <= 1 {
                for chunk in chunks {
                    let mut got = Vec::new();
                    let err =
                        crate::history::fetch_chunk(&client, &source, chunk, &mut got, answers);
                    all_traces.append(&mut got);
                    if err.is_some() {
                        last_err = err;
                    }
                    if let Some(tr) = tracker {
                        tr.advance(target_idx, "waveforms", chunk.len() as u32);
                    }
                }
            } else {
                let next_idx = AtomicUsize::new(0);
                let part_results = scoped_map(
                    0..workers,
                    |_| {
                        let mut local_traces = Vec::new();
                        let mut local_err = None;
                        let mut local_answers = Answers::default();
                        while let Some(chunk) = chunks.get(next_idx.fetch_add(1, Ordering::Relaxed))
                        {
                            let mut got = Vec::new();
                            let err = crate::history::fetch_chunk(
                                &client,
                                &source,
                                chunk,
                                &mut got,
                                &mut local_answers,
                            );
                            local_traces.append(&mut got);
                            if err.is_some() {
                                local_err = err;
                            }
                            if let Some(tr) = tracker {
                                tr.advance(target_idx, "waveforms", chunk.len() as u32);
                            }
                        }
                        (local_traces, local_err, local_answers)
                    },
                    |_| {
                        (
                            Vec::new(),
                            Some("history fetch worker panicked".to_string()),
                            Answers::default(),
                        )
                    },
                );
                for (mut traces, err, part_answers) in part_results {
                    all_traces.append(&mut traces);
                    answers.merge(part_answers);
                    if err.is_some() {
                        last_err = err;
                    }
                }
            }
            let traces = if all_traces.is_empty() {
                match last_err {
                    Some(err) => Err(err),
                    None => Ok(all_traces),
                }
            } else {
                Ok(all_traces)
            };
            if stations.is_empty() && !list.is_empty() {
                let mut fetched = Vec::new();
                ask_stations(&client, &station_queries_for(&list), |_, answer, _| {
                    fetched.extend(answer.unwrap_or_default());
                });
                stations = keep_window_epochs(fetched, t0, t1);
            }
            if let Ok(ref fetched_traces) = traces
                && !fetched_traces.is_empty()
            {
                let mut trace_nslcs: Vec<Nslc> =
                    fetched_traces.iter().map(|tr| tr.nslc.clone()).collect();
                sort_unique(&mut trace_nslcs);
                let resp_stations = fetch_and_cache_fdsn_responses(
                    target_idx,
                    &client,
                    endpoint,
                    &trace_nslcs,
                    t0 - HISTORY_MARGIN_S,
                    t1 + HISTORY_MARGIN_S,
                    tracker,
                );
                merge_station_responses(&mut stations, resp_stations);
            }
            (traces, stations)
        }
    }
}

/// Queries FDSN `level=response` StationXML for any channels in `channels`
/// that do not yet have an active epoch in the response store at
/// `0.5 * (t0 + t1)`, caches all multi-stage epochs there as `fdsn` rows
/// (never replacing a stored epoch), and returns parsed `Station` PAZ
/// metadata. The write names the `response_epochs` table, so every window and
/// engine hears of it (docs/STATE.md, "Responses").
pub(super) fn fetch_and_cache_fdsn_responses(
    target_idx: usize,
    client: &FdsnClient,
    endpoint: &str,
    channels: &[Nslc],
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> Vec<Station> {
    let t_mid = 0.5 * (t0 + t1);
    let missing: Vec<&Nslc> = channels
        .iter()
        .filter(|n| !crate::responses::has_response_at(n, t_mid))
        .collect();
    cache_fdsn_responses(target_idx, client, endpoint, &missing, t0, t1, tracker)
}

/// [`fetch_and_cache_fdsn_responses`] for `missing`, channels already known
/// to have no stored epoch at `0.5 * (t0 + t1)`.
fn cache_fdsn_responses(
    target_idx: usize,
    client: &FdsnClient,
    endpoint: &str,
    missing: &[&Nslc],
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> Vec<Station> {
    const RESP_STATION_CHUNK: usize = 12;
    const RESP_BATCH_WEIGHT: u32 = 2;
    if missing.is_empty() {
        return Vec::new();
    }

    // Group missing channels by (net, sta) so StationXML queries stay tight and fast.
    let mut by_sta: BTreeMap<StationId, Vec<&Nslc>> = BTreeMap::new();
    for &n in missing {
        by_sta.entry(n.station_id()).or_default().push(n);
    }
    let sta_entries: Vec<(StationId, Vec<&Nslc>)> = by_sta.into_iter().collect();
    let batch_count = sta_entries.len().div_ceil(RESP_STATION_CHUNK) as u32;
    if let Some(tr) = tracker {
        tr.add_work(
            target_idx,
            "responses",
            batch_count.saturating_mul(RESP_BATCH_WEIGHT),
        );
    }
    let source_label = format!("FDSN ({endpoint})");
    let mut out_stations = Vec::new();

    for (batch_idx, chunk) in sta_entries.chunks(RESP_STATION_CHUNK).enumerate() {
        let q = StationQuery {
            network: Some(join_unique(chunk.iter().map(|(sid, _)| sid.net.as_str()))),
            station: Some(join_unique(chunk.iter().map(|(sid, _)| sid.sta.as_str()))),
            channel: Some(join_unique(
                chunk
                    .iter()
                    .flat_map(|(_, list)| list.iter().map(|n| n.cha.as_str())),
            )),
            start: Some(t0),
            end: Some(t1),
            ..StationQuery::default()
        };
        match client.responses_xml(&q) {
            Ok(Some(xml)) if !xml.trim().is_empty() => {
                match crate::responses::import_stationxml_str(&xml, &source_label) {
                    Ok(added) if added > 0 => {
                        log::info!(
                            "responses: cached {added} FDSN StationXML epoch(s) from {endpoint}"
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        log::warn!(
                            "responses: failed to parse FDSN StationXML from {endpoint}: {err}"
                        );
                    }
                }
                if let Ok(parsed_stas) = qn_net::parse_station_xml(&xml) {
                    out_stations.extend(keep_window_epochs(parsed_stas, t0, t1));
                }
            }
            Ok(_) => {}
            Err(qn_net::FdsnError::Http {
                status: status @ (400 | 405 | 501),
                message,
            }) => {
                log::info!(
                    "responses: {endpoint} does not support StationXML level=response (HTTP {status}: {message}); skipping remaining batches"
                );
                if let Some(tr) = tracker {
                    let remaining_batches = batch_count.saturating_sub(batch_idx as u32);
                    tr.advance(
                        target_idx,
                        "responses",
                        remaining_batches.saturating_mul(RESP_BATCH_WEIGHT),
                    );
                }
                break;
            }
            Err(err) => {
                log::warn!("responses: FDSN level=response query failed on {endpoint}: {err}");
            }
        }
        if let Some(tr) = tracker {
            tr.advance(target_idx, "responses", RESP_BATCH_WEIGHT);
        }
    }
    out_stations
}

/// Fetches missing FDSN `level=response` StationXML for `channels` across
/// `endpoints` (in priority order) and caches them in the response store.
/// Returns how many new response epochs were stored.
pub fn fetch_fdsn_responses_for_channels(
    endpoints: &[String],
    channels: &[Nslc],
    t0: Epoch,
    t1: Epoch,
) -> usize {
    if endpoints.is_empty() || channels.is_empty() {
        return 0;
    }
    let t_mid = 0.5 * (t0 + t1);
    let before = crate::responses::responses_summary().epoch_count;
    for endpoint in endpoints {
        let ep = endpoint.trim();
        if ep.is_empty() || validate_http_base_url(ep).is_err() {
            continue;
        }
        let remaining: Vec<&Nslc> = channels
            .iter()
            .filter(|n| !crate::responses::has_response_at(n, t_mid))
            .collect();
        if remaining.is_empty() {
            break;
        }
        let client = FdsnClient::new_with_timeout(ep, Duration::from_secs(15));
        let _ = cache_fdsn_responses(0, &client, ep, &remaining, t0, t1, None);
    }
    crate::responses::responses_summary()
        .epoch_count
        .saturating_sub(before)
}

/// Fills in what `existing` lacks from `incoming`, the same station:
/// coordinates when it has none, the name when empty, the response of a
/// channel epoch without one, and the epochs it does not have. A response
/// only goes to its own epoch, or to a channel without dates.
fn merge_station_into(existing: &mut Station, incoming: Station) {
    if (!existing.lat.is_finite() || !existing.lon.is_finite())
        && incoming.lat.is_finite()
        && incoming.lon.is_finite()
    {
        existing.lat = incoming.lat;
        existing.lon = incoming.lon;
        existing.elev_m = incoming.elev_m;
    }
    if existing.name.is_empty() {
        existing.name = incoming.name;
    }
    for ch in incoming.channels {
        match existing.channels.iter_mut().find(|c| same_epoch(c, &ch)) {
            Some(known) => {
                if known.paz.is_none() && ch.paz.is_some() {
                    known.paz = ch.paz;
                    known.sensitivity = ch.sensitivity;
                    known.sensitivity_freq = ch.sensitivity_freq;
                    known.units = ch.units;
                }
            }
            None => existing.channels.push(ch),
        }
    }
}

/// Of each channel the epochs that `t0`..`t1` touches, else the last one,
/// by channel and start. Stations without a channel are left out.
fn keep_window_epochs(mut stations: Vec<Station>, t0: Epoch, t1: Epoch) -> Vec<Station> {
    let touches = |ch: &ChannelInfo| {
        ch.start.is_none_or(|start| start <= t1) && ch.end.is_none_or(|end| end > t0)
    };
    for st in &mut stations {
        let mut by_key: BTreeMap<(String, String), Vec<ChannelInfo>> = BTreeMap::new();
        for ch in st.channels.drain(..) {
            by_key
                .entry((ch.loc.clone(), ch.cha.clone()))
                .or_default()
                .push(ch);
        }
        for mut epochs in by_key.into_values() {
            epochs.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(Equal));
            if epochs.iter().any(touches) {
                epochs.retain(touches);
            } else {
                epochs.drain(..epochs.len() - 1);
            }
            st.channels.append(&mut epochs);
        }
    }
    stations.retain(|st| !st.channels.is_empty());
    stations.sort_by(|a, b| a.id.cmp(&b.id));
    stations
}

/// Merges each of `incoming` into the station of `target` with its id
/// ([`merge_station_into`]), or adds it at the end.
pub(super) fn merge_station_responses(target: &mut Vec<Station>, incoming: Vec<Station>) {
    for st in incoming {
        match target.iter_mut().find(|s| s.id == st.id) {
            Some(existing) => merge_station_into(existing, st),
            None => target.push(st),
        }
    }
}

/// `codes` sorted, each once, joined with commas.
fn join_unique<'a>(codes: impl IntoIterator<Item = &'a str>) -> String {
    let unique: BTreeSet<&str> = codes.into_iter().collect();
    unique.into_iter().collect::<Vec<_>>().join(",")
}

/// Stations asked for with wildcard channels, by network and at most 32 at a
/// time, the ExpTech FDSN limit [`station_queries_for`] respects too.
fn wildcard_batches(wildcards: &[StationId]) -> Vec<Vec<StationId>> {
    const MAX_STATIONS_PER_QUERY: usize = 32;
    let mut stations = wildcards.to_vec();
    stations.sort();
    stations
        .chunk_by(|a, b| a.net == b.net)
        .flat_map(|network| network.chunks(MAX_STATIONS_PER_QUERY))
        .map(<[StationId]>::to_vec)
        .collect()
}

/// The lookup of one of [`wildcard_batches`], over `window` when given.
fn wildcard_query(batch: &[StationId], window: Option<(Epoch, Epoch)>) -> StationQuery {
    StationQuery {
        network: Some(join_unique(batch.iter().map(|s| s.net.as_str()))),
        station: Some(join_unique(batch.iter().map(|s| s.sta.as_str()))),
        channel: Some(STATION_QUERY_CHANNELS.into()),
        start: window.map(|w| w.0),
        end: window.map(|w| w.1),
        ..StationQuery::default()
    }
}

/// Fetches every history target in parallel (one thread per source, each
/// with its own bounded dataselect workers), then retries the stations that
/// got no samples on the fallback sources, one round per source in page
/// order. Returns the traces, station metadata, and the per-station report
/// (`None` when the targets named no channels).
pub(super) fn fetch_history_targets(
    targets: &[HistoryFetchTarget],
    fallbacks: &[HistoryFallbackSource],
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> (
    Result<Vec<Trace>, String>,
    Vec<Station>,
    Option<HistoryReport>,
) {
    if let Some(tr) = tracker {
        tr.init_targets(targets.len());
    }
    let stop_flag = Mutex::new(false);
    let stop_cv = std::sync::Condvar::new();
    let (results, ledger) = std::thread::scope(|scope| {
        let heartbeat = tracker.map(|tr| {
            let stop_flag = &stop_flag;
            let stop_cv = &stop_cv;
            scope.spawn(move || {
                let mut stopped = stop_flag.lock().unwrap_or_else(|e| e.into_inner());
                while !*stopped {
                    let (guard, _) = stop_cv
                        .wait_timeout(stopped, Duration::from_secs(1))
                        .unwrap_or_else(|e| e.into_inner());
                    stopped = guard;
                    if *stopped {
                        break;
                    }
                    tr.tick();
                }
            })
        });
        let mut ledger = Ledger::default();
        let mut results = run_history_targets(targets, 0, timeout, t0, t1, tracker);
        for (target, fetch) in targets.iter().zip(&results) {
            let key = SourceKey::new(&target.id, &target.endpoint);
            for (sid, attempt) in &fetch.attempts {
                ledger.record(sid.clone(), key.clone(), attempt.clone(), false);
            }
        }
        loop {
            let plan = ledger.plan_round(fallbacks);
            if plan.is_empty() {
                break;
            }
            let round: Vec<HistoryFetchTarget> = plan
                .iter()
                .map(|(idx, sids)| {
                    let source = &fallbacks[*idx];
                    HistoryFetchTarget {
                        id: source.id.clone(),
                        name: source.name.clone(),
                        protocol: SourceProtocol::Fdsn,
                        endpoint: source.endpoint.clone(),
                        filter: String::new(),
                        channels: sids
                            .iter()
                            .map(|sid| Nslc::new(&sid.net, &sid.sta, "*", "*"))
                            .collect(),
                    }
                })
                .collect();
            let base = tracker.map_or(0, |tr| tr.add_fallback_targets(round.len()));
            let fetched = run_history_targets(&round, base, timeout, t0, t1, tracker);
            for (target, fetch) in round.iter().zip(&fetched) {
                let key = SourceKey::new(&target.id, &target.endpoint);
                for (sid, attempt) in &fetch.attempts {
                    ledger.record(sid.clone(), key.clone(), attempt.clone(), true);
                }
            }
            results.extend(fetched);
        }
        {
            let mut stopped = stop_flag.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
            stop_cv.notify_all();
        }
        if let Some(hb) = heartbeat {
            let _ = hb.join();
        }
        (results, ledger)
    });
    let report = (!ledger.is_empty()).then(|| ledger.report());
    if let Some(report) = &report {
        log::info!("{}", report.summary_line());
    }
    let mut all_traces = Vec::new();
    let mut stations_by_id: BTreeMap<StationId, Station> = BTreeMap::new();
    let mut errors = Vec::new();
    for fetch in results {
        match fetch.traces {
            Ok(mut list) => all_traces.append(&mut list),
            Err(err) => errors.push(err),
        }
        for st in fetch.stations {
            match stations_by_id.entry(st.id.clone()) {
                Entry::Occupied(mut known) => merge_station_into(known.get_mut(), st),
                Entry::Vacant(slot) => {
                    slot.insert(st);
                }
            }
        }
    }
    let traces = if all_traces.is_empty() && !errors.is_empty() {
        Err(errors.join("; "))
    } else {
        Ok(all_traces)
    };
    (traces, stations_by_id.into_values().collect(), report)
}

/// Runs `targets` in parallel, one thread each; progress indices start at
/// `base`.
fn run_history_targets(
    targets: &[HistoryFetchTarget],
    base: usize,
    timeout: Duration,
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> Vec<TargetFetch> {
    scoped_map(
        targets.iter().enumerate(),
        |(i, target)| {
            let target_idx = base + i;
            let out = fetch_one_history_target(target_idx, target, timeout, t0, t1, tracker);
            if let Some(tr) = tracker {
                tr.finish_target(target_idx);
            }
            out
        },
        |(_, target)| {
            let err = "history fetch panicked".to_string();
            let label = history_source_label(target);
            let mut sids: Vec<StationId> = target.channels.iter().map(Nslc::station_id).collect();
            sids.sort();
            sids.dedup();
            let attempts = sids
                .into_iter()
                .map(|sid| {
                    let attempt =
                        Answers::default().attempt(&sid, false, (&label, &target.name), Some(&err));
                    (sid, attempt)
                })
                .collect();
            TargetFetch {
                traces: Err(err),
                stations: Vec::new(),
                attempts,
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use qn_core::{ChannelInfo, Paz, ResponseUnits};
    use std::io::{BufRead, Write};

    use super::*;
    use crate::history::HistoryOutcome;
    use crate::service::streams::tests::mock_stations;

    fn paz(gain: f64) -> Paz {
        Paz {
            zeros: Vec::new(),
            poles: Vec::new(),
            normalization: 1.0,
            normalization_freq: 1.0,
            sensitivity: gain,
            sensitivity_freq: 1.0,
            input_units: ResponseUnits::Velocity,
            hertz: false,
        }
    }

    fn channel(cha: &str, gain: Option<f64>) -> ChannelInfo {
        ChannelInfo {
            cha: cha.into(),
            rate: 20.0,
            sensitivity: gain,
            sensitivity_freq: gain.map(|_| 1.0),
            units: if gain.is_some() {
                ResponseUnits::Acceleration
            } else {
                ResponseUnits::Velocity
            },
            paz: gain.map(paz),
            ..ChannelInfo::default()
        }
    }

    fn station(sta: &str, lat: f64, name: &str, channels: Vec<ChannelInfo>) -> Station {
        Station {
            id: StationId::new("TW", sta),
            lat,
            lon: if lat.is_finite() { 121.0 } else { f64::NAN },
            elev_m: if lat.is_finite() { 100.0 } else { 0.0 },
            name: name.into(),
            channels,
        }
    }

    /// A station seen again takes coordinates and name only where it had
    /// none, a response only on a channel without one, and channels it
    /// lacked; a new station is added at the end.
    #[test]
    fn merging_stations_fills_only_what_is_missing() {
        let mut target = vec![
            station(
                "NACB",
                f64::NAN,
                "",
                vec![channel("BHZ", None), channel("HHZ", Some(1.0))],
            ),
            station("SSLB", 23.0, "Kept", vec![channel("BHZ", None)]),
        ];
        let incoming = vec![
            station(
                "NACB",
                24.0,
                "Nanao",
                vec![
                    channel("HHZ", Some(9.0)),
                    // Only the response is taken, not the rate.
                    ChannelInfo {
                        rate: 50.0,
                        ..channel("BHZ", Some(2.0))
                    },
                    channel("EHZ", None),
                ],
            ),
            station("SSLB", 25.0, "Other", Vec::new()),
            station("YULB", 22.0, "Yuli", vec![channel("BHZ", None)]),
        ];
        merge_station_responses(&mut target, incoming);

        let nacb = station(
            "NACB",
            24.0,
            "Nanao",
            vec![
                channel("BHZ", Some(2.0)),
                channel("HHZ", Some(1.0)),
                channel("EHZ", None),
            ],
        );
        let want = vec![
            nacb,
            station("SSLB", 23.0, "Kept", vec![channel("BHZ", None)]),
            station("YULB", 22.0, "Yuli", vec![channel("BHZ", None)]),
        ];
        assert_eq!(target, want);

        // One station at a time, as the merge of every source's stations.
        let mut one = station("NACB", f64::NAN, "", vec![channel("BHZ", None)]);
        merge_station_into(
            &mut one,
            station("NACB", 24.0, "Nanao", vec![channel("BHZ", Some(2.0))]),
        );
        assert_eq!(
            one,
            station("NACB", 24.0, "Nanao", vec![channel("BHZ", Some(2.0))])
        );
    }

    /// A response goes to its own epoch only: an older instrument's never
    /// becomes the newer one's.
    #[test]
    fn a_merged_response_stays_with_its_epoch() {
        let epoch = |start, end, gain| ChannelInfo {
            start: Some(start),
            end,
            ..channel("BHZ", gain)
        };
        let mut known = station("NACB", 24.0, "", vec![epoch(200.0, None, None)]);
        let old = epoch(100.0, Some(200.0), Some(2.0));
        merge_station_into(&mut known, station("NACB", 24.0, "", vec![old.clone()]));
        assert_eq!(known.channels, [epoch(200.0, None, None), old.clone()]);
        let new = epoch(200.0, None, Some(5.0));
        merge_station_into(&mut known, station("NACB", 24.0, "", vec![new.clone()]));
        assert_eq!(known.channels, [new.clone(), old.clone()]);

        // Beside an entry without dates, not into it: at any other time the
        // response stays unknown.
        let undated = channel("BHZ", None);
        let mut known = station("NACB", 24.0, "", vec![undated.clone()]);
        merge_station_into(&mut known, station("NACB", 24.0, "", vec![new.clone()]));
        assert_eq!(known.channels, [undated, new]);
        let nslc = known.nslcs().remove(0);
        let gain = |t| known.channel(&nslc, Some(t)).and_then(|c| c.sensitivity);
        assert_eq!((gain(150.0), gain(250.0)), (None, Some(5.0)));
    }

    /// A window over a change of instrument keeps both epochs, one outside
    /// all of them the last.
    #[test]
    fn a_window_keeps_every_epoch_it_touches() {
        let epoch = |start, end| ChannelInfo {
            start: Some(start),
            end,
            ..channel("BHZ", None)
        };
        let all = vec![
            epoch(200.0, Some(300.0)),
            epoch(0.0, Some(100.0)),
            epoch(100.0, Some(200.0)),
        ];
        let kept = |t0, t1| -> Vec<f64> {
            let list = vec![station("NACB", 24.0, "", all.clone())];
            let kept = keep_window_epochs(list, t0, t1);
            kept[0].channels.iter().filter_map(|c| c.start).collect()
        };
        assert_eq!(kept(150.0, 250.0), [100.0, 200.0]);
        assert_eq!(kept(100.0, 150.0), [100.0]);
        assert_eq!(kept(300.0, 400.0), [200.0]);
        assert!(keep_window_epochs(vec![station("NACB", 24.0, "", vec![])], 0.0, 1.0).is_empty());
    }

    #[test]
    fn join_unique_sorts_and_drops_repeats() {
        assert_eq!(join_unique(["TW", "IU", "TW", "BH"]), "BH,IU,TW");
        assert_eq!(join_unique(["BHZ"]), "BHZ");
        assert_eq!(join_unique(std::iter::empty()), "");
    }

    /// Each station is told why its own lookup failed: another batch's answer
    /// says nothing about it.
    #[test]
    fn a_failed_station_lookup_is_reported_for_its_own_stations() {
        let (url, log) = mock_stations(|target| {
            if target.contains("network=X1") {
                (500, "down")
            } else {
                (204, "")
            }
        });
        let fetch = |endpoint: &str| {
            let target = HistoryFetchTarget {
                id: "a".into(),
                protocol: SourceProtocol::Fdsn,
                endpoint: endpoint.into(),
                channels: vec![
                    Nslc::new("X1", "AAA", "*", "*"),
                    Nslc::new("X2", "BBB", "*", "*"),
                ],
                ..HistoryFetchTarget::default()
            };
            let timeout = Duration::from_secs(5);
            fetch_one_history_target(0, &target, timeout, 1000.0, 1060.0, None)
                .attempts
                .into_iter()
                .map(|(sid, attempt)| (sid.sta, attempt.outcome, attempt.status))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fetch(&url),
            [
                ("AAA".into(), HistoryOutcome::Http, Some(500)),
                ("BBB".into(), HistoryOutcome::NoChannels, None)
            ]
        );
        assert_eq!(
            log.lock().unwrap().len(),
            4,
            "with the window, then without"
        );
        // Nobody there: both stations get the reason.
        let [aaa, bbb] = fetch("http://127.0.0.1:1").try_into().unwrap();
        assert_ne!(aaa.1, HistoryOutcome::NoChannels);
        assert_eq!((aaa.1, aaa.2), (bbb.1, bbb.2));
    }

    #[test]
    fn wildcard_station_queries_batches_by_network_and_station_limit() {
        let mut wildcards: Vec<StationId> = (0..33)
            .map(|i| StationId::new("TW", &format!("S{i:02}")))
            .collect();
        wildcards.push(StationId::new("IU", "TATO"));
        let batches = wildcard_batches(&wildcards);
        // Network-isolated: IU first (sorted), then TW split 32 + 1.
        assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), [1, 32, 1]);
        let first = wildcard_query(&batches[0], Some((100.0, 200.0)));
        assert_eq!(first.network.as_deref(), Some("IU"));
        assert_eq!(first.station.as_deref(), Some("TATO"));
        assert_eq!(first.channel.as_deref(), Some(STATION_QUERY_CHANNELS));
        assert_eq!((first.start, first.end), (Some(100.0), Some(200.0)));
        let full = wildcard_query(&batches[1], None);
        assert_eq!(full.network.as_deref(), Some("TW"));
        assert_eq!(full.station.unwrap().split(',').count(), 32);
        assert_eq!((full.start, full.end), (None, None));
        let rest = wildcard_query(&batches[2], None);
        assert_eq!(rest.station.as_deref(), Some("S32"));
    }

    #[test]
    fn history_waveform_fetch_uses_one_connection_for_data_and_metadata() {
        // Persistent WaveServer mock: GETSCNLRAW for GOOD, GETCHANNELS
        // metadata for GOOD, echoing request ids.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let conns2 = conns.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                conns2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Ok(mut writer) = stream.try_clone() else {
                    continue;
                };
                let mut reader = std::io::BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.is_empty() {
                        break;
                    }
                    let tokens: Vec<&str> = line.split_whitespace().collect();
                    if line.starts_with("GETSCNLRAW:") {
                        let req_id = tokens.get(1).copied().unwrap_or("1");
                        let mut buf = vec![0u8; 64 + 16];
                        buf[4..8].copy_from_slice(&4i32.to_le_bytes());
                        buf[8..16].copy_from_slice(&1000.0f64.to_le_bytes());
                        buf[24..32].copy_from_slice(&20.0f64.to_le_bytes());
                        buf[32..36].copy_from_slice(b"GOOD");
                        buf[39..41].copy_from_slice(b"TW");
                        buf[48..51].copy_from_slice(b"BHZ");
                        buf[52..54].copy_from_slice(b"--");
                        buf[57..59].copy_from_slice(b"i4");
                        for i in 0..4usize {
                            buf[64 + i * 4..68 + i * 4].copy_from_slice(&(i as i32).to_le_bytes());
                        }
                        let mut out = format!(
                            "{req_id} 1 GOOD BHZ TW -- F i4 1000.0 1000.15 {}\n",
                            buf.len()
                        )
                        .into_bytes();
                        out.extend_from_slice(&buf);
                        if writer.write_all(&out).is_err() {
                            break;
                        }
                    } else if line.starts_with("GETCHANNELS:") {
                        let req_id = tokens.get(1).copied().unwrap_or("1");
                        let out =
                            format!("{req_id} 1\n1:GOOD$BHZ$TW$--:0:0:121.0:24.0:100.0::counts\n");
                        if writer.write_all(out.as_bytes()).is_err() {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
        });
        let target = HistoryFetchTarget {
            id: "test".into(),
            protocol: SourceProtocol::Winston,
            endpoint: addr,
            channels: vec![Nslc::new("TW", "GOOD", "", "BHZ")],
            ..HistoryFetchTarget::default()
        };
        let fetch =
            fetch_one_history_target(0, &target, Duration::from_secs(5), 990.0, 1010.0, None);
        assert_eq!(fetch.traces.as_ref().unwrap().len(), 1);
        assert_eq!(fetch.stations.len(), 1);
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
