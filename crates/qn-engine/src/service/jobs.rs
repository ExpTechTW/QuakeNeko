//! Worker-pool jobs, their results, and the fetch worker loop.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use qn_core::{Epoch, Nslc, Station, Trace};
use qn_net::{
    DataRequest, EventQuery, EventSummary, FdsnClient, SeedLinkConn, StationQuery, WaveServerClient,
};

use crate::history::{HistoryFallbackSource, HistoryReport};

use super::api::HistoryProgressView;
use super::discovery::{discover_seedlink_host, discover_source_streams};
use super::history_fetch::fetch_history_targets;
use super::history_probe::HistoryFetchTarget;
use super::history_progress::HistoryProgressTracker;
use super::source_config::DataSourceConfig;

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
    Stations {
        generation: u64,
        source_idx: usize,
        client: Box<FdsnClient>,
        query: StationQuery,
    },
    Discover {
        generation: u64,
        source_idx: usize,
        config: DataSourceConfig,
        timeout: Duration,
    },
    /// Shared `INFO STREAMS` discovery for one or more SeedLink sources pointing
    /// at the same `host:port`, with optional 6-hour disk cache and reusable TCP
    /// connection hand-off.
    DiscoverSeedlinkHost {
        generation: u64,
        host_key: String,
        host: String,
        sources: Vec<(usize, DataSourceConfig)>,
        timeout: Duration,
        cache_dir: Option<PathBuf>,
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
        fallback_stations: Vec<Station>,
    },
}

pub(super) enum JobOut {
    Fetch {
        id: u64,
        result: Result<Vec<Trace>, String>,
    },
    Stations {
        generation: u64,
        source_idx: usize,
        result: Result<Vec<Station>, String>,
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
        fallback_stations: Vec<Station>,
        report: Option<HistoryReport>,
    },
}

pub(super) struct DiscoverHostItem {
    pub(super) source_idx: usize,
    pub(super) streams: Vec<Nslc>,
    pub(super) warning: Option<String>,
    pub(super) error: Option<String>,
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
                        ArchiveClient::WaveServer(c) => {
                            let mut got = Vec::new();
                            let mut ws_err = None;
                            for nslc in &remaining {
                                match c.get_raw(nslc, t0, t1) {
                                    Ok(mut traces) => got.append(&mut traces),
                                    Err(err) => ws_err = Some(err.to_string()),
                                }
                            }
                            if got.is_empty() {
                                match ws_err {
                                    Some(err) => Err(err),
                                    None => Ok(got),
                                }
                            } else {
                                Ok(got)
                            }
                        }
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
                generation,
                source_idx,
                client,
                query,
            } => JobOut::Stations {
                generation,
                source_idx,
                result: client.stations(&query).map_err(|e| e.to_string()),
            },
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
                cache_dir,
                cache_ttl,
                cancel,
            } => {
                let (results, all_streams, reused_conn) = discover_seedlink_host(
                    &host,
                    &sources,
                    timeout,
                    cache_dir.as_deref(),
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
                    ArchiveClient::WaveServer(c) => {
                        let mut all = Vec::new();
                        let mut last_err = None;
                        for nslc in &nslcs {
                            match c.get_raw(nslc, t0, t1) {
                                Ok(mut traces) => all.append(&mut traces),
                                Err(err) => last_err = Some(err.to_string()),
                            }
                        }
                        if all.is_empty() {
                            match last_err {
                                Some(err) => Err(err),
                                None => Ok(all),
                            }
                        } else {
                            Ok(all)
                        }
                    }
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
                fallback_stations,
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
                    fallback_stations,
                    report,
                }
            }
        };
        if tx.send(out).is_err() {
            break;
        }
    }
}
