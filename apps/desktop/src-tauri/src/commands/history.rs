//! History queries: region probes, global station search and archive fetches.
//! The page names archives by source id; the engine resolves them from the
//! settings (docs/STATE.md P13).

use std::sync::Arc;
use std::time::Duration;

use qn_core::Nslc;
use qn_engine::{
    HistorySourceCatalog, HistorySourceRequest, history_queries,
    probe_history_region as engine_probe_history_region,
};
use serde::Deserialize;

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
    let sources = hub
        .shared
        .config
        .view()
        .map_err(|err| err.to_string())?
        .sources;
    let queries = history_queries(&sources, &source_ids);
    tauri::async_runtime::spawn_blocking(move || {
        engine_probe_history_region(
            &queries,
            min_lat,
            max_lat,
            min_lon,
            max_lon,
            t0,
            t1,
            Duration::from_secs(20),
        )
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub(crate) async fn search_global_stations(
    query: String,
    limit: Option<usize>,
) -> Result<Vec<qn_net::GlobalStationEntry>, String> {
    let cap = limit.unwrap_or(60).clamp(1, 200);
    tauri::async_runtime::spawn_blocking(move || qn_net::search_global_stations(&query, cap))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub(crate) fn fetch_history(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    t0: f64,
    t1: f64,
    targets: Vec<HistoryTargetInput>,
) -> Result<(), String> {
    hub.fetch_history(window.label(), t0, t1, parse_history_targets(targets)?)
}
