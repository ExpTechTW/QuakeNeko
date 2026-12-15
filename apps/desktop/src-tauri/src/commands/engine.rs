//! Commands that forward to an engine. Views and events go to the caller's
//! engine; sources, the monitor and NTP go to the live one (see [`ShellHub`]).

use std::sync::Arc;
use std::time::Duration;

use qn_engine::{
    DataSourceConfig, HelicorderSpec, SourceTestResult, ViewportSpec, test_source_connection,
};
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::audio;
use crate::hub::ShellHub;
use crate::intents::{EventCommand, MonitorCommand};

#[tauri::command]
pub(crate) fn engine_info(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<&'static str, String> {
    Ok(hub.shell_for(window.label())?.engine_info())
}

#[tauri::command]
pub(crate) fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub(crate) fn monitor_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: MonitorCommand,
) -> Result<(), String> {
    hub.monitor_command(window.label(), cmd)
}

#[tauri::command]
pub(crate) fn play_alert_sound(audio: tauri::State<'_, audio::AudioEngine>, kind: Option<String>) {
    audio.play(audio::SoundKind::parse(kind.as_deref()));
}

#[tauri::command]
pub(crate) fn event_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: EventCommand,
) -> Result<(), String> {
    hub.shell_for(window.label())?.event_command(cmd)
}

#[tauri::command]
pub(crate) fn set_viewport(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    spec: ViewportSpec,
) -> Result<(), String> {
    hub.shell_for(window.label())?.set_viewport(spec)
}

#[tauri::command]
pub(crate) fn set_helicorder(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    spec: HelicorderSpec,
) -> Result<(), String> {
    hub.shell_for(window.label())?.set_helicorder(spec)
}

#[tauri::command]
pub(crate) fn remove_viewport(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: String,
) -> Result<(), String> {
    hub.shell_for(window.label())?.remove_viewport(id)
}

#[tauri::command]
pub(crate) fn connect_sources(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    sources: Vec<DataSourceConfig>,
    refresh: Option<bool>,
) -> Result<(), String> {
    hub.connect_sources(window.label(), sources, refresh.unwrap_or(false))
}

#[tauri::command]
pub(crate) fn refresh_source_fdsn(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    id: String,
) -> Result<(), String> {
    hub.refresh_source_fdsn(window.label(), id)
}

#[tauri::command]
pub(crate) fn search_available_streams(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<String>, String> {
    hub.shell_for(window.label())?
        .search_available_streams(query, limit.unwrap_or(60))
}

#[tauri::command]
pub(crate) async fn list_available_stations(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<Vec<qn_engine::AvailableServerStation>, String> {
    let shell = hub.shell_for(window.label())?;
    tauri::async_runtime::spawn_blocking(move || shell.list_available_stations())
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub(crate) fn subscribe_channels(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslcs: Vec<String>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.subscribe_channels(nslcs)
}

#[tauri::command]
pub(crate) fn unsubscribe_channels(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslcs: Vec<String>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.unsubscribe_channels(nslcs)
}

#[tauri::command]
pub(crate) async fn test_source(source: DataSourceConfig) -> Result<SourceTestResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        test_source_connection(&source, Duration::from_secs(12))
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub(crate) fn set_ntp_server(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    host: String,
) -> Result<(), String> {
    hub.set_ntp_server(window.label(), &host)
}

#[tauri::command]
pub(crate) fn disconnect(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<(), String> {
    hub.disconnect(window.label())
}

#[tauri::command]
pub(crate) fn subscribe_frames(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    hub.shell_for(window.label())?
        .subscribe_frames(window.label(), channel)
}

#[tauri::command]
pub(crate) fn subscribe_events(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    channel: Channel<Value>,
) -> Result<(), String> {
    hub.shell_for(window.label())?
        .subscribe_events(window.label(), channel)
}

#[tauri::command]
pub(crate) fn frame_drawn(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) {
    if let Ok(shell) = hub.shell_for(window.label()) {
        shell.frame_drawn(Some(&app));
    }
}
