//! History queries: region probes, global station search and archive fetches.
//! The page names archives by source id; the engine resolves them from the
//! settings (docs/STATE.md, "History sources").

use std::sync::Arc;
use std::time::Duration;

use qn_core::Nslc;
use qn_engine::{HistorySourceCatalog, HistorySourceRequest, SharedState, history_queries};
use serde::Deserialize;

use super::blocking;
use crate::hub::ShellHub;

/// One `targets` entry of `fetch_history`: an archive by source id and the
/// channels picked from it.
#[derive(Deserialize)]
pub(crate) struct HistoryTargetInput {
    source_id: String,
    #[serde(default)]
    channels: Vec<String>,
}

/// The requests of `targets`; refused on the first channel that is not
/// `NET.STA.LOC.CHA`.
pub(crate) fn parse_history_targets(
    list: Vec<HistoryTargetInput>,
) -> Result<Vec<HistorySourceRequest>, String> {
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let mut channels = Vec::with_capacity(item.channels.len());
        for ch in item.channels {
            channels.push(Nslc::parse(&ch).ok_or_else(|| format!("invalid channel NSLC '{ch}'"))?);
        }
        out.push(HistorySourceRequest {
            source_id: item.source_id,
            channels,
        });
    }
    Ok(out)
}

/// What the archives `source_ids` names hold in a region and time range.
#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_region(
    shared: &SharedState,
    source_ids: &[String],
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: f64,
    t1: f64,
) -> Result<Vec<HistorySourceCatalog>, String> {
    let sources = shared.config.view().map_err(|err| err.to_string())?.sources;
    Ok(qn_engine::probe_history_region(
        &history_queries(&sources, source_ids),
        min_lat,
        max_lat,
        min_lon,
        max_lon,
        t0,
        t1,
        Duration::from_secs(20),
    ))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn probe_history_region(
    hub: tauri::State<'_, Arc<ShellHub>>,
    source_ids: Vec<String>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: f64,
    t1: f64,
) -> Result<Vec<HistorySourceCatalog>, String> {
    let shared = Arc::clone(&hub.shared);
    blocking(move || {
        probe_region(
            &shared,
            &source_ids,
            min_lat,
            max_lat,
            min_lon,
            max_lon,
            t0,
            t1,
        )
    })
    .await?
}

#[tauri::command]
pub(crate) async fn search_global_stations(
    query: String,
    limit: Option<usize>,
) -> Result<Vec<qn_net::GlobalStationEntry>, String> {
    let cap = limit.unwrap_or(60).clamp(1, 200);
    blocking(move || qn_net::search_global_stations(&query, cap)).await
}

#[tauri::command]
pub(crate) fn fetch_history(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    t0: f64,
    t1: f64,
    targets: Vec<HistoryTargetInput>,
) -> Result<(), String> {
    let requests = parse_history_targets(targets)?;
    hub.shell_for(window.label())?
        .fetch_history(t0, t1, requests)
}
