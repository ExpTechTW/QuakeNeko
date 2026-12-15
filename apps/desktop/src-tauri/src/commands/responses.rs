//! Channel analysis and the instrument response database.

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

#[tauri::command]
pub(crate) fn get_responses_summary(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let mut summary = qn_engine::responses_summary();
    if summary.db_path.is_empty()
        && let Ok(db_path) = hub.responses_db_path()
    {
        if let Ok(init_summary) = qn_engine::init_responses_db(&db_path) {
            return Ok(init_summary);
        }
        summary.db_path = db_path.display().to_string();
    }
    Ok(summary)
}

#[tauri::command]
pub(crate) async fn import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let db_path = hub.responses_db_path()?;
    let srcs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let summary = tauri::async_runtime::spawn_blocking(move || {
        qn_engine::import_response_paths(&db_path, &srcs)
    })
    .await
    .map_err(|err| err.to_string())??;
    hub.refresh_responses_all(false);
    Ok(summary)
}

#[tauri::command]
pub(crate) async fn pick_and_import_response_files(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    let db_path = hub.responses_db_path()?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Import Response Files (RESP / SeisComP XML / StationXML)")
            .pick_files();
        let Some(paths) = picked else {
            return Ok(None);
        };
        if paths.is_empty() {
            return Ok(None);
        }
        qn_engine::import_response_paths(&db_path, &paths).map(Some)
    })
    .await
    .map_err(|err| err.to_string())??;
    if result.is_some() {
        hub.refresh_responses_all(false);
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn pick_and_import_response_folders(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Option<qn_engine::ResponseInventorySummary>, String> {
    let db_path = hub.responses_db_path()?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Import Response Folders (RESP / SeisComP XML / StationXML)")
            .pick_folders();
        let Some(paths) = picked else {
            return Ok(None);
        };
        if paths.is_empty() {
            return Ok(None);
        }
        qn_engine::import_response_paths(&db_path, &paths).map(Some)
    })
    .await
    .map_err(|err| err.to_string())??;
    if result.is_some() {
        hub.refresh_responses_all(false);
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn query_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
    filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<qn_engine::ResponseEpochEntry>, String> {
    let db_path = hub.responses_db_path()?;
    let q = filter.unwrap_or_default();
    let cap = limit.unwrap_or(100);
    tauri::async_runtime::spawn_blocking(move || {
        if qn_engine::responses_summary().db_path.is_empty() {
            let _ = qn_engine::init_responses_db(&db_path);
        }
        qn_engine::query_responses(&q, cap)
    })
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
    let summary = tauri::async_runtime::spawn_blocking(move || {
        qn_engine::delete_response_epoch(&net, &sta, &loc, &cha, start_ms)
    })
    .await
    .map_err(|err| err.to_string())??;
    hub.refresh_responses_all(true);
    Ok(summary)
}

#[tauri::command]
pub(crate) async fn clear_responses(
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<qn_engine::ResponseInventorySummary, String> {
    let summary = tauri::async_runtime::spawn_blocking(qn_engine::clear_responses)
        .await
        .map_err(|err| err.to_string())??;
    hub.refresh_responses_all(true);
    Ok(summary)
}
