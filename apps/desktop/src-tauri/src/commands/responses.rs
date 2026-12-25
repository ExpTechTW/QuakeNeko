//! Channel analysis and the instrument response epochs in the settings store.

use std::path::PathBuf;
use std::sync::Arc;

use qn_engine::SharedState;

use super::blocking;
use crate::hub::ShellHub;

/// The page's `calibration` of a channel analysis; automatic without one.
pub(crate) fn calibration_mode(name: Option<&str>) -> qn_engine::CalibrationMode {
    match name {
        Some("gdms") => qn_engine::CalibrationMode::Gdms,
        _ => qn_engine::CalibrationMode::Auto,
    }
}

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
    let mode = calibration_mode(calibration.as_deref());
    blocking(move || shell.analyze_channel(nslc, t0, t1, mode)).await?
}

/// Every station's seismic intensity over `[t0, t1]`, for the map's 震度
/// mode. A request replaced by a newer one fails with `superseded`.
#[tauri::command]
pub(crate) async fn intensity_map(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    t0: f64,
    t1: f64,
) -> Result<qn_engine::IntensityMapView, String> {
    let shell = hub.shell_for(window.label())?;
    blocking(move || shell.intensity_map(t0, t1)).await?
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
    blocking(move || shell.inspect_channel(nslc, t0, t1)).await?
}

// The response epochs live in the settings store (P15). Every write marks
// the `response_epochs` table; the `qn-shared` thread then publishes the
// `responses` notice into every window and sends `RefreshResponses` to every
// engine (docs/STATE.md R5, D18), so these commands notify nobody. The
// temporary epochs, kept in memory until QuakeNeko quits, are a second store
// that thread hears the same way. Every command answers the summary of both
// ([`SharedState::responses_summary`]).

/// Runs `change` on the shared state off the async runtime, then reads the
/// summary of both stores.
async fn change_responses<T: Send + 'static>(
    hub: &ShellHub,
    change: impl FnOnce(&SharedState) -> Result<T, String> + Send + 'static,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let shared = Arc::clone(&hub.shared);
    blocking(move || {
        change(&shared)?;
        Ok(shared.responses_summary())
    })
    .await?
}

#[tauri::command]
pub(crate) fn get_responses_summary(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> qn_engine::ResponseInventorySummary {
    hub.shared.responses_summary()
}

/// Splits paths dropped on a window into response files and everything
/// else, from what the files hold ([`qn_engine::classify_dropped_paths`]).
#[tauri::command]
pub(crate) async fn classify_dropped_paths(
    paths: Vec<String>,
) -> Result<qn_engine::DroppedPaths, String> {
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    blocking(move || qn_engine::classify_dropped_paths(&srcs)).await
}

#[tauri::command]
pub(crate) async fn import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    change_responses(&hub, move |shared| shared.responses.import_paths(&srcs)).await
}

/// Imports files and folders as temporary epochs: in memory until QuakeNeko
/// quits, never written to the response library. The summary's
/// `temporary_last_import` has the counts.
#[tauri::command]
pub(crate) async fn import_temporary_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    change_responses(&hub, move |shared| {
        shared.temporary_responses.import_paths(&srcs)
    })
    .await
}

/// Picks files (or folders) and imports them; `None` when nothing was picked.
async fn pick_and_import(
    hub: &ShellHub,
    folders: bool,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    let shared = Arc::clone(&hub.shared);
    blocking(move || {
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
            Some(paths) if !paths.is_empty() => {
                shared.responses.import_paths(&paths)?;
                Ok(Some(shared.responses_summary()))
            }
            _ => Ok(None),
        }
    })
    .await?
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
    blocking(move || responses.query(&q, cap)).await?
}

/// [`query_responses`] over the temporary epochs; every row says
/// `temporary`.
#[tauri::command]
pub(crate) async fn query_temporary_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
    filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<qn_engine::ResponseEpochEntry>, String> {
    let responses = hub.shared.temporary_responses.clone();
    let q = filter.unwrap_or_default();
    let cap = limit.unwrap_or(100);
    blocking(move || responses.query(&q, cap)).await?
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
    change_responses(&hub, move |shared| {
        shared
            .responses
            .delete_epoch(&net, &sta, &loc, &cha, start_ms)
    })
    .await
}

/// Removes one temporary epoch; no saved epoch is touched.
#[tauri::command]
pub(crate) async fn delete_temporary_response_epoch(
    hub: tauri::State<'_, Arc<ShellHub>>,
    net: String,
    sta: String,
    loc: String,
    cha: String,
    start_ms: i64,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    change_responses(&hub, move |shared| {
        shared
            .temporary_responses
            .delete_epoch(&net, &sta, &loc, &cha, start_ms)
    })
    .await
}

#[tauri::command]
pub(crate) async fn clear_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    change_responses(&hub, |shared| shared.responses.clear()).await
}

/// Removes every temporary epoch; no saved epoch is touched.
#[tauri::command]
pub(crate) async fn clear_temporary_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    change_responses(&hub, |shared| shared.temporary_responses.clear()).await
}

/// Saves one temporary epoch into the response library as an imported one
/// (the same key replaces), then removes it from the temporary epochs.
#[tauri::command]
pub(crate) async fn save_temporary_response_epoch(
    hub: tauri::State<'_, Arc<ShellHub>>,
    net: String,
    sta: String,
    loc: String,
    cha: String,
    start_ms: i64,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    change_responses(&hub, move |shared| {
        shared.temporary_responses.promote_epoch_into(
            &shared.responses,
            &net,
            &sta,
            &loc,
            &cha,
            start_ms,
        )
    })
    .await
}

/// Saves every temporary epoch into the response library.
#[tauri::command]
pub(crate) async fn save_temporary_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    change_responses(&hub, |shared| {
        shared
            .temporary_responses
            .promote_all_into(&shared.responses)
    })
    .await
}
