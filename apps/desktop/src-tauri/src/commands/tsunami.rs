//! The tsunami simulations (docs/STATE.md, "Tsunami simulations"). They
//! belong to the live engine, whichever window asks.

use std::sync::Arc;

use qn_engine::{
    TsunamiCatalog, TsunamiField, TsunamiOutcomeView, TsunamiRequest, TsunamiResolution,
};
use serde::Serialize;
use tauri::ipc::Response;

use super::blocking;
use super::files::{png_base64, save_png_dialog};
use crate::hub::ShellHub;

/// The run that was put in the queue.
#[derive(Debug, Serialize)]
pub(crate) struct Started {
    pub(crate) id: u64,
}

#[tauri::command]
pub(crate) async fn tsunami_catalog(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<TsunamiCatalog, String> {
    Ok(hub.live_for(window.label())?.engine.tsunami().catalog())
}

/// What the blanks of `request` will be, and what the run will cost.
#[tauri::command]
pub(crate) async fn tsunami_resolve(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    request: TsunamiRequest,
) -> Result<TsunamiResolution, String> {
    let live = hub.live_for(window.label())?;
    blocking(move || live.engine.tsunami().resolve(&request)).await
}

#[tauri::command]
pub(crate) async fn tsunami_start(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    request: TsunamiRequest,
) -> Result<Started, String> {
    let live = hub.live_for(window.label())?;
    let id = blocking(move || live.engine.tsunami().start(request)).await??;
    Ok(Started { id })
}

/// What run `id` was started with; null when it was closed.
#[tauri::command]
pub(crate) async fn tsunami_request(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
) -> Result<Option<TsunamiRequest>, String> {
    Ok(hub.live_for(window.label())?.engine.tsunami().request(id))
}

#[tauri::command]
pub(crate) async fn tsunami_cancel(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
) -> Result<(), String> {
    hub.live_for(window.label())?.engine.tsunami().cancel(id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn tsunami_close(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
) -> Result<(), String> {
    hub.live_for(window.label())?.engine.tsunami().close(id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn tsunami_outcome(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
) -> Result<TsunamiOutcomeView, String> {
    hub.live_for(window.label())?.engine.tsunami().outcome(id)
}

/// A field as a picture: its bytes, not JSON ([`qn_engine::Tsunami::field`]).
#[tauri::command]
pub(crate) async fn tsunami_field(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
    field: TsunamiField,
    grid: usize,
    frame: Option<usize>,
) -> Result<Response, String> {
    let live = hub.live_for(window.label())?;
    let bytes = blocking(move || live.engine.tsunami().field(id, field, grid, frame)).await??;
    Ok(Response::new(bytes))
}

/// The report picture of a finished run, base64 PNG.
#[tauri::command]
pub(crate) async fn render_tsunami_png(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
    theme: String,
    tz_offset_secs: i32,
) -> Result<String, String> {
    let live = hub.live_for(window.label())?;
    let png = blocking(move || live.render_tsunami_png(id, &theme, tz_offset_secs)).await??;
    Ok(png_base64(&png))
}

/// The report picture, saved where the user picks: the path written, or
/// `None` when the dialog was cancelled.
#[tauri::command]
pub(crate) async fn save_tsunami_png(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: u64,
    theme: String,
    tz_offset_secs: i32,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    let live = hub.live_for(window.label())?;
    let png = blocking(move || live.render_tsunami_png(id, &theme, tz_offset_secs)).await??;
    save_png_dialog(
        &app,
        &png,
        "Save Tsunami Simulation Image",
        default_name,
        "quakeneko-tsunami.png",
    )
}
