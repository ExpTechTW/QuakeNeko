//! Worker-pool jobs, their results, and the fetch worker loop.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use qn_core::{Epoch, Hypocenter, Nslc, Station, Trace};
use qn_net::{
    DataRequest, EventQuery, EventSummary, FdsnClient, SeedLinkConn, StationQuery,
    WaveServerClient, WaveServerSession,
};
use qn_store::Store;

use crate::history::{HistoryFallbackSource, HistoryReport};
use crate::sources::DataSourceConfig;

use super::api::HistoryProgressView;
use super::discovery::{discover_seedlink_host, discover_source_streams};
use super::global_stations::{GlobalListing, SpanRequest, fetch_spans, list_global_stations};
use super::history_fetch::fetch_history_targets;
use super::history_probe::HistoryFetchTarget;
use super::history_progress::HistoryProgressTracker;
use super::streams::ask_stations;

#[derive(Clone)]
pub(super) enum ArchiveClient {
    Fdsn(FdsnClient),
    WaveServer(WaveServerClient),
}

pub(super) enum Job {
    Fetch {
        id: u64,
        clients: Vec<ArchiveClient>,
        nslcs: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    /// The station queries of one request, asked in turn: a large
    /// subscription must not keep every worker from the waveforms.
    Stations {
        request: u64,
        source_idx: usize,
        client: Box<FdsnClient>,
        queries: Vec<StationQuery>,
    },
    Discover {
        generation: u64,
        source_idx: usize,
        config: DataSourceConfig,
        timeout: Duration,
    },
    /// Shared `INFO STREAMS` discovery for one or more SeedLink sources pointing
    /// at the same `host:port`, with the optional 6-hour cache in the store and
    /// reusable TCP connection hand-off.
    DiscoverSeedlinkHost {
        generation: u64,
        host_key: String,
        host: String,
        sources: Vec<(usize, DataSourceConfig)>,
        timeout: Duration,
        /// The store whose `cache_seedlink_streams` table caches listings;
        /// `None` caches nothing.
        cache: Option<Store>,
        cache_ttl: Duration,
        cancel: Arc<AtomicBool>,
    },
    PollSource {
        generation: u64,
        source_idx: usize,
        client: ArchiveClient,
        nslcs: Vec<Nslc>,
        t0: Epoch,
        t1: Epoch,
    },
    Catalog {
        id: u64,
        client: Box<FdsnClient>,
        query: EventQuery,
    },
    HistoryFetch {
        seq: u64,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
        timeout: Duration,
        t0: Epoch,
        t1: Epoch,
    },
    /// 加入全球測站's station query ([`crate::global_stations::station_query`])
    /// to each service in order until one lists a global station for an
    /// origin at `hypo` ([`list_global_stations`]).
    GlobalStations {
        seq: u64,
        clients: Vec<FdsnClient>,
        query: StationQuery,
        hypo: Hypocenter,
    },
    /// 加入全球測站's records and responses of the chosen channels
    /// ([`fetch_spans`]).
    GlobalFetch {
        seq: u64,
        client: Box<FdsnClient>,
        requests: Vec<SpanRequest>,
        /// Fetch the records too (a review desk); else only the responses.
        waveforms: bool,
        cancel: Arc<AtomicBool>,
    },
    /// The review desk's teleseismic spans its records lack, with their
    /// responses ([`fetch_spans`]).
    DeskSpans {
        seq: u64,
        client: Box<FdsnClient>,
        requests: Vec<SpanRequest>,
        cancel: Arc<AtomicBool>,
    },
}

pub(super) enum JobOut {
    Fetch {
        id: u64,
        result: Result<Vec<Trace>, String>,
    },
    /// One answer of a [`Job::Stations`]; `last` ends the request.
    Stations {
        request: u64,
        source_idx: usize,
        result: Result<Vec<Station>, String>,
        last: bool,
    },
    Discover {
        generation: u64,
        source_idx: usize,
        streams: Vec<Nslc>,
        stations: Vec<Station>,
        warning: Option<String>,
        error: Option<String>,
    },
    DiscoverSeedlinkHost {
        generation: u64,
        host_key: String,
        results: Vec<DiscoverHostItem>,
        all_streams: Vec<Nslc>,
        reused_conn: Option<SeedLinkConn>,
    },
    PollSource {
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Trace>, String>,
    },
    Catalog {
        id: u64,
        result: Result<Vec<EventSummary>, String>,
    },
    HistoryProgress {
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        progress: HistoryProgressView,
    },
    HistoryFetch {
        seq: u64,
        t0: Epoch,
        t1: Epoch,
        traces: Result<Vec<Trace>, String>,
        stations: Vec<Station>,
        report: Option<HistoryReport>,
    },
    GlobalStations {
        seq: u64,
        listing: GlobalListing,
    },
    /// Stations of a [`Job::GlobalFetch`] done out of all of them.
    GlobalProgress {
        seq: u64,
        done: u32,
        total: u32,
    },
    GlobalFetch {
        seq: u64,
        traces: Result<Vec<Trace>, String>,
        stations: Vec<Station>,
    },
    /// The channels of a [`Job::DeskSpans`] request that answered.
    DeskProgress {
        seq: u64,
        channels: Vec<Nslc>,
    },
    DeskSpans {
        seq: u64,
        traces: Result<Vec<Trace>, String>,
        stations: Vec<Station>,
    },
}

pub(super) struct DiscoverHostItem {
    pub(super) source_idx: usize,
    pub(super) streams: Vec<Nslc>,
    pub(super) warning: Option<String>,
    pub(super) error: Option<String>,
}

/// `nslcs` over `[t0, t1]` from WaveServer `client`, one request each,
/// reusing a single WaveServer session within the batch. A failed request
/// poisons the session; it is dropped and the next channel opens a fresh
/// session (the failed request itself is never retried). Every trace
/// returned, or the last error when there are none.
fn fetch_waveserver(
    client: &WaveServerClient,
    nslcs: &[Nslc],
    t0: Epoch,
    t1: Epoch,
) -> Result<Vec<Trace>, String> {
    let mut all = Vec::new();
    let mut last_err = None;
    let mut session: Option<WaveServerSession> = None;
    for nslc in nslcs {
        if session.is_none() {
            session = match WaveServerSession::new(client) {
                Ok(s) => Some(s),
                Err(err) => {
                    last_err = Some(err.to_string());
                    continue;
                }
            };
        }
        match session.as_mut().unwrap().get_raw(nslc, t0, t1) {
            Ok(mut traces) => all.append(&mut traces),
            Err(err) => {
                last_err = Some(err.to_string());
                session = None;
            }
        }
    }
    match last_err {
        Some(err) if all.is_empty() => Err(err),
        _ => Ok(all),
    }
}

pub(super) fn fetch_worker(rx: Receiver<Job>, tx: Sender<JobOut>) {
    while let Ok(job) = rx.recv() {
        let out = match job {
            Job::Fetch {
                id,
                clients,
                nslcs,
                t0,
                t1,
            } => {
                let mut all = Vec::new();
                let mut remaining = nslcs;
                let mut last_err = None;
                let mut any_ok = false;
                for client in clients {
                    if remaining.is_empty() {
                        break;
                    }
                    let res = match client {
                        ArchiveClient::Fdsn(c) => {
                            let reqs: Vec<DataRequest> = remaining
                                .iter()
                                .map(|n| DataRequest::from_nslc(n, t0, t1))
                                .collect();
                            let mut got = Vec::new();
                            let mut errs = Vec::new();
                            crate::monitor::fetch_chunk_adaptive(&c, &reqs, &mut got, &mut errs);
                            if !got.is_empty() || errs.is_empty() {
                                Ok(got)
                            } else {
                                Err(errs.join("; "))
                            }
                        }
                        ArchiveClient::WaveServer(c) => fetch_waveserver(&c, &remaining, t0, t1),
                    };
                    match res {
                        Ok(mut traces) => {
                            any_ok = true;
                            if !traces.is_empty() {
                                let received: BTreeSet<Nslc> =
                                    traces.iter().map(|t| t.nslc.clone()).collect();
                                remaining.retain(|n| !received.contains(n));
                                all.append(&mut traces);
                            }
                        }
                        Err(err) => {
                            last_err = Some(err);
                        }
                    }
                }
                let result = if !all.is_empty() || any_ok {
                    Ok(all)
                } else if let Some(err) = last_err {
                    Err(err)
                } else {
                    Ok(all)
                };
                JobOut::Fetch { id, result }
            }
            Job::Stations {
                request,
                source_idx,
                client,
                queries,
            } => {
                ask_stations(&client, &queries, |query, answer, last| {
                    let result = answer.map_err(|err| {
                        let net = query.network.as_deref().unwrap_or("*");
                        let sta = query.station.as_deref().unwrap_or("*");
                        format!("{net}.{sta}: {err}")
                    });
                    let _ = tx.send(JobOut::Stations {
                        request,
                        source_idx,
                        result,
                        last,
                    });
                });
                continue;
            }
            Job::Discover {
                generation,
                source_idx,
                config,
                timeout,
            } => {
                let (streams, stations, warning, error) = discover_source_streams(&config, timeout);
                JobOut::Discover {
                    generation,
                    source_idx,
                    streams,
                    stations,
                    warning,
                    error,
                }
            }
            Job::DiscoverSeedlinkHost {
                generation,
                host_key,
                host,
                sources,
                timeout,
                cache,
                cache_ttl,
                cancel,
            } => {
                let (results, all_streams, reused_conn) = discover_seedlink_host(
                    &host,
                    &sources,
                    timeout,
                    cache.as_ref(),
                    cache_ttl,
                    &cancel,
                );
                JobOut::DiscoverSeedlinkHost {
                    generation,
                    host_key,
                    results,
                    all_streams,
                    reused_conn,
                }
            }
            Job::PollSource {
                generation,
                source_idx,
                client,
                nslcs,
                t0,
                t1,
            } => {
                let result = match client {
                    ArchiveClient::Fdsn(c) => {
                        let reqs: Vec<DataRequest> = nslcs
                            .iter()
                            .map(|n| DataRequest::from_nslc(n, t0, t1))
                            .collect();
                        c.dataselect(&reqs).map_err(|e| e.to_string())
                    }
                    ArchiveClient::WaveServer(c) => fetch_waveserver(&c, &nslcs, t0, t1),
                };
                JobOut::PollSource {
                    generation,
                    source_idx,
                    result,
                }
            }
            Job::Catalog { id, client, query } => JobOut::Catalog {
                id,
                result: client.events(&query).map_err(|err| err.to_string()),
            },
            Job::HistoryFetch {
                seq,
                targets,
                fallback_sources,
                timeout,
                t0,
                t1,
            } => {
                let tracker = HistoryProgressTracker::new(seq, t0, t1, tx.clone());
                let (traces, stations, report) = fetch_history_targets(
                    &targets,
                    &fallback_sources,
                    timeout,
                    t0,
                    t1,
                    Some(&tracker),
                );
                JobOut::HistoryFetch {
                    seq,
                    t0,
                    t1,
                    traces,
                    stations,
                    report,
                }
            }
            Job::GlobalStations {
                seq,
                clients,
                query,
                hypo,
            } => JobOut::GlobalStations {
                seq,
                listing: list_global_stations(&clients, &query, &hypo),
            },
            Job::GlobalFetch {
                seq,
                client,
                requests,
                waveforms,
                cancel,
            } => {
                let report = |_: &[Nslc], done: u32, total: u32| {
                    let _ = tx.send(JobOut::GlobalProgress { seq, done, total });
                };
                let (traces, stations) =
                    fetch_spans(&client, &requests, waveforms, &cancel, &report);
                JobOut::GlobalFetch {
                    seq,
                    traces,
                    stations,
                }
            }
            Job::DeskSpans {
                seq,
                client,
                requests,
                cancel,
            } => {
                let report = |channels: &[Nslc], _: u32, _: u32| {
                    let _ = tx.send(JobOut::DeskProgress {
                        seq,
                        channels: channels.to_vec(),
                    });
                };
                let (traces, stations) = fetch_spans(&client, &requests, true, &cancel, &report);
                JobOut::DeskSpans {
                    seq,
                    traces,
                    stations,
                }
            }
        };
        if tx.send(out).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use crossbeam_channel::unbounded;

    use super::*;

    /// One TRACEBUF2 packet of `i4` samples.
    fn tracebuf2(nslc: &Nslc, start: f64, rate: f64, samples: &[i32]) -> Vec<u8> {
        const HEADER: usize = 64;
        let mut buf = vec![0u8; HEADER + samples.len() * 4];
        buf[4..8].copy_from_slice(&(samples.len() as i32).to_le_bytes());
        buf[8..16].copy_from_slice(&start.to_le_bytes());
        let end = start + (samples.len().saturating_sub(1) as f64) / rate;
        buf[16..24].copy_from_slice(&end.to_le_bytes());
        buf[24..32].copy_from_slice(&rate.to_le_bytes());
        buf[32..32 + nslc.sta.len()].copy_from_slice(nslc.sta.as_bytes());
        buf[39..39 + nslc.net.len()].copy_from_slice(nslc.net.as_bytes());
        buf[48..48 + nslc.cha.len()].copy_from_slice(nslc.cha.as_bytes());
        buf[52..54].copy_from_slice(b"--");
        buf[55..57].copy_from_slice(b"20");
        buf[57..59].copy_from_slice(b"i4");
        for (i, s) in samples.iter().enumerate() {
            let off = HEADER + i * 4;
            buf[off..off + 4].copy_from_slice(&s.to_le_bytes());
        }
        buf
    }

    /// A loopback WaveServer: station `GOOD` has four samples, `NONE` no
    /// data (`FN`), and any other station answers its own name as an
    /// unknown flag. Serves multiple requests per connection, echoing the
    /// request id. Returns the client and the connection count.
    fn mock_wave_server_counted() -> (
        WaveServerClient,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let conns2 = conns.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                conns2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Ok(mut writer) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.is_empty() {
                        break;
                    }
                    // GETSCNLRAW: <id> STA CHA NET LOC t0 t1
                    let tokens: Vec<&str> = line.split_whitespace().collect();
                    if tokens.len() < 5 || tokens[0] != "GETSCNLRAW:" {
                        break;
                    }
                    let (req_id, sta, cha, net) = (tokens[1], tokens[2], tokens[3], tokens[4]);
                    let reply = match sta {
                        "GOOD" => {
                            let nslc = Nslc::new(net, sta, "", cha);
                            let payload = tracebuf2(&nslc, 1000.0, 20.0, &[1, -2, 3, 4]);
                            let mut out = format!(
                                "{req_id} 1 {sta} {cha} {net} -- F i4 1000.0 1000.15 {}\n",
                                payload.len()
                            )
                            .into_bytes();
                            out.extend_from_slice(&payload);
                            out
                        }
                        "NONE" => format!("{req_id} 1 {sta} {cha} {net} -- FN\n").into_bytes(),
                        other => format!("{req_id} 1 {sta} {cha} {net} -- X{other}\n").into_bytes(),
                    };
                    if writer.write_all(&reply).is_err() {
                        break;
                    }
                }
            }
        });
        (
            WaveServerClient::new(&addr).with_timeout(Duration::from_secs(5)),
            conns,
        )
    }

    fn mock_wave_server() -> WaveServerClient {
        mock_wave_server_counted().0
    }

    /// What the worker answers to a poll and to a one-client fetch of
    /// `stations` (`TW.<sta>..BHZ`) over [990, 1010].
    fn poll_and_fetch(
        client: &WaveServerClient,
        stations: &[&str],
    ) -> [Result<Vec<String>, String>; 2] {
        let (job_tx, job_rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        let worker = std::thread::spawn(move || fetch_worker(job_rx, out_tx));
        let nslcs: Vec<Nslc> = stations
            .iter()
            .map(|sta| Nslc::new("TW", sta, "", "BHZ"))
            .collect();
        job_tx
            .send(Job::PollSource {
                generation: 1,
                source_idx: 0,
                client: ArchiveClient::WaveServer(client.clone()),
                nslcs: nslcs.clone(),
                t0: 990.0,
                t1: 1010.0,
            })
            .unwrap();
        job_tx
            .send(Job::Fetch {
                id: 2,
                clients: vec![ArchiveClient::WaveServer(client.clone())],
                nslcs,
                t0: 990.0,
                t1: 1010.0,
            })
            .unwrap();
        drop(job_tx);
        let names = |result: Result<Vec<Trace>, String>| {
            result.map(|traces| {
                traces
                    .iter()
                    .map(|t| format!("{} {} {:?}", t.nslc, t.start, t.data))
                    .collect()
            })
        };
        let mut poll = None;
        let mut fetch = None;
        for out in out_rx.iter() {
            match out {
                JobOut::PollSource { result, .. } => poll = Some(names(result)),
                JobOut::Fetch { result, .. } => fetch = Some(names(result)),
                _ => panic!("unexpected job output"),
            }
        }
        worker.join().unwrap();
        [poll.unwrap(), fetch.unwrap()]
    }

    /// Traces of every channel that has some; the last error only when no
    /// channel had any.
    #[test]
    fn wave_server_polls_and_fetches_keep_traces_over_errors() {
        let client = mock_wave_server();
        let good = Ok(vec!["TW.GOOD..BHZ 1000 [1.0, -2.0, 3.0, 4.0]".to_string()]);
        for stations in [&["BAD", "GOOD", "NONE"][..], &["GOOD"]] {
            assert_eq!(
                poll_and_fetch(&client, stations),
                [good.clone(), good.clone()]
            );
        }
        let last = Err("server flag XBAD2".to_string());
        assert_eq!(
            poll_and_fetch(&client, &["BAD1", "NONE", "BAD2"]),
            [last.clone(), last]
        );
        let empty = Ok(Vec::new());
        for stations in [&["NONE"][..], &[]] {
            assert_eq!(
                poll_and_fetch(&client, stations),
                [empty.clone(), empty.clone()]
            );
        }
    }

    #[test]
    fn wave_server_batch_reuses_session_but_reconnects_after_flag_error() {
        let (client, conns) = mock_wave_server_counted();
        let good = Nslc::new("TW", "GOOD", "", "BHZ");
        let none = Nslc::new("TW", "NONE", "", "BHZ");
        let bad = Nslc::new("TW", "BAD", "", "BHZ");
        // GOOD + NONE (benign FN) on one session: one connection, traces kept.
        assert_eq!(
            fetch_waveserver(&client, &[good.clone(), none.clone()], 990.0, 1010.0)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 1);
        // BAD (flag error) poisons the session; GOOD then opens a new one.
        assert_eq!(
            fetch_waveserver(&client, &[bad, good], 990.0, 1010.0)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(conns.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
}
