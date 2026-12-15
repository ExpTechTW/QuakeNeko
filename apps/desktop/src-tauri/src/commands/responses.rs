//! Channel analysis and the instrument response epochs in the settings store.

use std::path::PathBuf;
use std::sync::Arc;

use crate::hub::ShellHub;

#[tauri::command]
pub(crate) async fn analyze_channel(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: String,
    t0: Option<f64>,
    t1: Option<f64>,
    calibration: Option<String>,
) -> Result<qn_engine::ChannelAnalysisReport, String> {
    let shell = hub.shell_for(window.label())?;
    let mode = match calibration.as_deref().unwrap_or("auto") {
        "gdms" => qn_engine::CalibrationMode::Gdms,
        _ => qn_engine::CalibrationMode::Auto,
    };
    tauri::async_runtime::spawn_blocking(move || shell.analyze_channel(nslc, t0, t1, mode))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub(crate) async fn inspect_channel(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: String,
    t0: Option<f64>,
    t1: Option<f64>,
) -> Result<qn_engine::ChannelDetailsReport, String> {
    let shell = hub.shell_for(window.label())?;
    tauri::async_runtime::spawn_blocking(move || shell.inspect_channel(nslc, t0, t1))
        .await
        .map_err(|err| err.to_string())?
}

// The response epochs live in the settings store (P15). Every write marks
// the `response_epochs` table; the `qn-shared` thread then publishes the
// `responses` notice into every window and sends `RefreshResponses` to every
// engine (docs/STATE.md R5, D18), so these commands notify nobody.

#[tauri::command]
pub(crate) fn get_responses_summary(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> qn_engine::ResponseInventorySummary {
    hub.shared.responses.summary()
}

#[tauri::command]
pub(crate) async fn import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let responses = hub.shared.responses.clone();
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    tauri::async_runtime::spawn_blocking(move || responses.import_paths(&srcs))
        .await
        .map_err(|err| err.to_string())?
}

/// Picks files (or folders) and imports them; `None` when nothing was picked.
async fn pick_and_import(
    hub: &ShellHub,
    folders: bool,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    let responses = hub.shared.responses.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let dialog = rfd::FileDialog::new();
        let picked = if folders {
            dialog
                .set_title("Import Response Folders (RESP / SeisComP XML / StationXML)")
                .pick_folders()
        } else {
            dialog
                .set_title("Import Response Files (RESP / SeisComP XML / StationXML)")
                .pick_files()
        };
        match picked {
            Some(paths) if !paths.is_empty() => responses.import_paths(&paths).map(Some),
            _ => Ok(None),
        }
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub(crate) async fn pick_and_import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    pick_and_import(&hub, false).await
}

#[tauri::command]
pub(crate) async fn pick_and_import_response_folders(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    pick_and_import(&hub, true).await
}

#[tauri::command]
pub(crate) async fn query_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
    filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<qn_engine::ResponseEpochEntry>, String> {
    let responses = hub.shared.responses.clone();
    let q = filter.unwrap_or_default();
    let cap = limit.unwrap_or(100);
    tauri::async_runtime::spawn_blocking(move || responses.query(&q, cap))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub(crate) async fn delete_response_epoch(
    hub: tauri::State<'_, Arc<ShellHub>>,
    net: String,
    sta: String,
    loc: String,
    cha: String,
    start_ms: i64,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let responses = hub.shared.responses.clone();
    tauri::async_runtime::spawn_blocking(move || {
        responses.delete_epoch(&net, &sta, &loc, &cha, start_ms)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub(crate) async fn clear_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let responses = hub.shared.responses.clone();
    tauri::async_runtime::spawn_blocking(move || responses.clear())
        .await
        .map_err(|err| err.to_string())?
}
