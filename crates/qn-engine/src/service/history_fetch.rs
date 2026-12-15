//! History waveform and response fetches, run off the actor thread.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use qn_core::{Epoch, Nslc, Station, StationId, Trace};
use qn_net::{DataRequest, FdsnClient, StationQuery, StreamFilter, WaveServerClient};

use crate::history::{
    Answer, Answers, HistoryAttempt, HistoryFallbackSource, HistoryReport, Ledger, SourceKey,
};
use crate::sources::SourceProtocol;

use super::discovery::{is_broadband_or_short, now_unix_secs};
use super::history_probe::{HistoryFetchTarget, history_fdsn_queries, keep_latest_station_epochs};
use super::history_progress::HistoryProgressTracker;
use super::source_test::validate_http_base_url;
use super::streams::{sort_unique, station_query_for, taiwan_fallback_streams};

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
            let list = if !target.channels.is_empty() {
                target.channels.clone()
            } else {
                match client.menu() {
                    Ok(entries) => {
                        let mut found: Vec<Nslc> = entries
                            .into_iter()
                            .map(|e| e.nslc)
                            .filter(|n| {
                                if !sf.is_empty() {
                                    sf.matches(n)
                                } else {
                                    is_broadband_or_short(&n.cha)
                                }
                            })
                            .collect();
                        sort_unique(&mut found);
                        found.truncate(60);
                        found
                    }
                    Err(_) => sf.exact_nslcs(),
                }
            };
            if let Some(tr) = tracker {
                tr.add_work(target_idx, "waveforms", list.len() as u32);
            }
            let mut all = Vec::new();
            let mut last_err = None;
            for n in &list {
                match client.get_raw(n, t0 - HISTORY_MARGIN_S, t1 + HISTORY_MARGIN_S) {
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
                client.winston_channels().unwrap_or_default()
            } else {
                Vec::new()
            };
            (traces, stations)
        }
        SourceProtocol::Fdsn | SourceProtocol::Seedlink => {
            if let Err(err) = validate_http_base_url(endpoint) {
                return (Err(err), Vec::new());
            }
            let client = FdsnClient::new(endpoint).with_timeout(timeout);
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
                    let mut nets: Vec<String> = wildcards.iter().map(|s| s.net.clone()).collect();
                    nets.sort();
                    nets.dedup();
                    let mut stas: Vec<String> = wildcards.iter().map(|s| s.sta.clone()).collect();
                    stas.sort();
                    stas.dedup();
                    let q_window = StationQuery {
                        network: Some(nets.join(",")),
                        station: Some(stas.join(",")),
                        channel: Some("BH?,HH?,SH?,EH?".into()),
                        start: Some(t0 - HISTORY_MARGIN_S),
                        end: Some(t1 + HISTORY_MARGIN_S),
                        ..StationQuery::default()
                    };
                    // The last lookup error stands only when no later
                    // lookup answered.
                    let mut lookup_err: Option<qn_net::FdsnError> = None;
                    let mut lookup = |q: &StationQuery| match client.stations(q) {
                        Ok(found) => {
                            lookup_err = None;
                            found
                        }
                        Err(err) => {
                            log::warn!(
                                "history: source {source}: GET {} failed for {}: {err}",
                                crate::history::redact_url(&client.station_url(
                                    q,
                                    qn_net::Level::Channel,
                                    "text"
                                )),
                                crate::history::station_list(&wildcards),
                            );
                            lookup_err = Some(err);
                            Vec::new()
                        }
                    };
                    let mut found = lookup(&q_window);
                    if found.is_empty() {
                        let q_any = StationQuery {
                            network: Some(nets.join(",")),
                            station: Some(stas.join(",")),
                            channel: Some("BH?,HH?,SH?,EH?".into()),
                            ..StationQuery::default()
                        };
                        found = lookup(&q_any);
                    }
                    let mid = 0.5 * (t0 + t1);
                    let active = keep_latest_station_epochs(found, mid);
                    for sid in &wildcards {
                        let mut resolved = false;
                        for st in active.iter().filter(|st| st.id == *sid) {
                            for ch in &st.channels {
                                concrete.push(Nslc::new(&st.id.net, &st.id.sta, &ch.loc, &ch.cha));
                                resolved = true;
                            }
                        }
                        if !resolved {
                            let answer = match &lookup_err {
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
                        let active = keep_latest_station_epochs(found, now);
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
                discovered.truncate(120);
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
                type Part = (Vec<Trace>, Option<String>, Answers);
                let part_results: Vec<Part> = std::thread::scope(|scope| {
                    let next_idx = &next_idx;
                    let chunks = &chunks;
                    let client = &client;
                    let source = &source;
                    let handles: Vec<_> = (0..workers)
                        .map(|_| {
                            scope.spawn(move || {
                                let mut local_traces = Vec::new();
                                let mut local_err = None;
                                let mut local_answers = Answers::default();
                                loop {
                                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                                    let Some(chunk) = chunks.get(i) else {
                                        break;
                                    };
                                    let mut got = Vec::new();
                                    let err = crate::history::fetch_chunk(
                                        client,
                                        source,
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
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| {
                            h.join().unwrap_or_else(|_| {
                                (
                                    Vec::new(),
                                    Some("history fetch worker panicked".into()),
                                    Answers::default(),
                                )
                            })
                        })
                        .collect()
                });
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
            if stations.is_empty()
                && let Some(q) = station_query_for(&list)
            {
                let now = now_unix_secs() as f64;
                stations = keep_latest_station_epochs(client.stations(&q).unwrap_or_default(), now);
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
/// engine hears of it (docs/STATE.md D18).
fn fetch_and_cache_fdsn_responses(
    target_idx: usize,
    client: &FdsnClient,
    endpoint: &str,
    channels: &[Nslc],
    t0: Epoch,
    t1: Epoch,
    tracker: Option<&HistoryProgressTracker>,
) -> Vec<Station> {
    const RESP_STATION_CHUNK: usize = 12;
    const RESP_BATCH_WEIGHT: u32 = 2;
    if channels.is_empty() {
        return Vec::new();
    }
    let t_mid = 0.5 * (t0 + t1);
    let missing: Vec<&Nslc> = channels
        .iter()
        .filter(|n| !crate::responses::has_response_at(n, t_mid))
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }

    // Group missing channels by (net, sta) so StationXML queries stay tight and fast.
    let mut by_sta: BTreeMap<StationId, Vec<&Nslc>> = BTreeMap::new();
    for n in missing {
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
        let mut nets: Vec<String> = chunk.iter().map(|(sid, _)| sid.net.clone()).collect();
        nets.sort();
        nets.dedup();
        let mut stas: Vec<String> = chunk.iter().map(|(sid, _)| sid.sta.clone()).collect();
        stas.sort();
        stas.dedup();
        let mut chas: Vec<String> = chunk
            .iter()
            .flat_map(|(_, list)| list.iter().map(|n| n.cha.clone()))
            .collect();
        chas.sort();
        chas.dedup();

        let q = StationQuery {
            network: Some(nets.join(",")),
            station: Some(stas.join(",")),
            channel: Some(chas.join(",")),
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
                    out_stations.extend(keep_latest_station_epochs(parsed_stas, t_mid));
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
        let remaining: Vec<Nslc> = channels
            .iter()
            .filter(|n| !crate::responses::has_response_at(n, t_mid))
            .cloned()
            .collect();
        if remaining.is_empty() {
            break;
        }
        let client = FdsnClient::new(ep).with_timeout(Duration::from_secs(15));
        let _ = fetch_and_cache_fdsn_responses(0, &client, ep, &remaining, t0, t1, None);
    }
    crate::responses::responses_summary()
        .epoch_count
        .saturating_sub(before)
}

fn merge_station_responses(target: &mut Vec<Station>, incoming: Vec<Station>) {
    for st in incoming {
        if let Some(existing) = target.iter_mut().find(|s| s.id == st.id) {
            if (!existing.lat.is_finite() || !existing.lon.is_finite())
                && st.lat.is_finite()
                && st.lon.is_finite()
            {
                existing.lat = st.lat;
                existing.lon = st.lon;
                existing.elev_m = st.elev_m;
            }
            if existing.name.is_empty() {
                existing.name = st.name;
            }
            for ch in st.channels {
                if let Some(ex_ch) = existing
                    .channels
                    .iter_mut()
                    .find(|c| c.loc == ch.loc && c.cha == ch.cha)
                {
                    if ex_ch.paz.is_none() && ch.paz.is_some() {
                        ex_ch.paz = ch.paz;
                        ex_ch.sensitivity = ch.sensitivity;
                        ex_ch.sensitivity_freq = ch.sensitivity_freq;
                        ex_ch.units = ch.units;
                    }
                } else {
                    existing.channels.push(ch);
                }
            }
        } else {
            target.push(st);
        }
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
            stations_by_id
                .entry(st.id.clone())
                .and_modify(|existing| {
                    if (!existing.lat.is_finite() || !existing.lon.is_finite())
                        && st.lat.is_finite()
                        && st.lon.is_finite()
                    {
                        existing.lat = st.lat;
                        existing.lon = st.lon;
                        existing.elev_m = st.elev_m;
                    }
                    if existing.name.is_empty() {
                        existing.name = st.name.clone();
                    }
                    for ch in &st.channels {
                        if let Some(ex_ch) = existing
                            .channels
                            .iter_mut()
                            .find(|c| c.loc == ch.loc && c.cha == ch.cha)
                        {
                            if ex_ch.paz.is_none() && ch.paz.is_some() {
                                ex_ch.paz = ch.paz.clone();
                                ex_ch.sensitivity = ch.sensitivity;
                                ex_ch.sensitivity_freq = ch.sensitivity_freq;
                                ex_ch.units = ch.units.clone();
                            }
                        } else {
                            existing.channels.push(ch.clone());
                        }
                    }
                })
                .or_insert(st);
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
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let target_idx = base + i;
                scope.spawn(move || {
                    let out =
                        fetch_one_history_target(target_idx, target, timeout, t0, t1, tracker);
                    if let Some(tr) = tracker {
                        tr.finish_target(target_idx);
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .zip(targets)
            .map(|(h, target)| {
                h.join().unwrap_or_else(|_| {
                    let err = "history fetch panicked".to_string();
                    let label = history_source_label(target);
                    let mut sids: Vec<StationId> =
                        target.channels.iter().map(Nslc::station_id).collect();
                    sids.sort();
                    sids.dedup();
                    let attempts = sids
                        .into_iter()
                        .map(|sid| {
                            let attempt = Answers::default().attempt(
                                &sid,
                                false,
                                (&label, &target.name),
                                Some(&err),
                            );
                            (sid, attempt)
                        })
                        .collect();
                    TargetFetch {
                        traces: Err(err),
                        stations: Vec::new(),
                        attempts,
                    }
                })
            })
            .collect()
    })
}
