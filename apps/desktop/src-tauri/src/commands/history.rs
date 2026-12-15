//! History queries: region probes, global station search and archive fetches.

use std::sync::Arc;
use std::time::Duration;

use qn_core::Nslc;
use qn_engine::{
    HistoryFallbackSource, HistoryFetchTarget, HistorySourceCatalog, HistorySourceQuery,
    SourceProtocol, probe_history_region as engine_probe_history_region,
};
use serde::Deserialize;

use crate::hub::ShellHub;

#[derive(Deserialize)]
pub(crate) struct HistoryTargetInput {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    protocol: SourceProtocol,
    endpoint: String,
    #[serde(default)]
    filter: String,
    #[serde(default)]
    channels: Vec<String>,
}

fn parse_history_targets(
    raw: Option<Vec<HistoryTargetInput>>,
) -> Result<Vec<HistoryFetchTarget>, String> {
    let Some(list) = raw else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let mut parsed = Vec::with_capacity(item.channels.len());
        for ch in item.channels {
            let n = Nslc::parse(&ch).ok_or_else(|| format!("invalid channel NSLC '{ch}'"))?;
            parsed.push(n);
        }
        out.push(HistoryFetchTarget {
            id: item.id,
            name: item.name,
            protocol: item.protocol,
            endpoint: item.endpoint,
            filter: item.filter,
            channels: parsed,
        });
    }
    Ok(out)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn probe_history_region(
    sources: Vec<HistorySourceQuery>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
    t0: f64,
    t1: f64,
) -> Result<Vec<HistorySourceCatalog>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        engine_probe_history_region(
            &sources,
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
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_history(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    t0: f64,
    t1: f64,
    fdsn_url: Option<String>,
    protocol: Option<SourceProtocol>,
    filter: Option<String>,
    targets: Option<Vec<HistoryTargetInput>>,
    fallbacks: Option<Vec<HistoryFallbackSource>>,
) -> Result<(), String> {
    let parsed_targets = parse_history_targets(targets)?;
    hub.fetch_history(
        window.label(),
        fdsn_url,
        protocol,
        filter,
        t0,
        t1,
        parsed_targets,
        fallbacks.unwrap_or_default(),
    )
}
