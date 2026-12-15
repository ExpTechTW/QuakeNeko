//! `config_command{cmd}` (docs/STATE.md 3.5): reads and writes the settings
//! store. The reply is the new view; every window, the caller included, also
//! gets it as a `config` notice from the `qn-shared` thread.

use std::sync::Arc;

use qn_engine::{ConfigCommand, ConfigView, SharedState};

use crate::hub::ShellHub;

/// The only window that may write the `workspace` section.
pub(crate) const MAIN_WINDOW: &str = "main";

/// `config_command` from window `caller`: the one implementation behind the
/// Tauri command and the bridge.
///
/// - `get`, `import_legacy`, `set`, `channel_prefs_set` and `clear_caches`
///   go to [`qn_engine::ConfigStore::apply`].
/// - `set{workspace}` is accepted only from the main window, so the
///   workspace has one writer.
/// - The source commands are refused: they come with the engine-owned
///   sources (docs/STATE.md P9).
pub(crate) fn run(
    shared: &SharedState,
    caller: &str,
    cmd: ConfigCommand,
) -> Result<ConfigView, String> {
    match &cmd {
        ConfigCommand::Set { section, .. } if section == "workspace" && caller != MAIN_WINDOW => {
            return Err(format!(
                "only the main window can change the workspace, not {caller}"
            ));
        }
        ConfigCommand::SourceUpsert { .. }
        | ConfigCommand::SourceRemove { .. }
        | ConfigCommand::SourceMove { .. }
        | ConfigCommand::SourcesApply
        | ConfigCommand::SourceConnect { .. }
        | ConfigCommand::SourceDisconnect { .. }
        | ConfigCommand::SourcesConnectAll
        | ConfigCommand::SourcesDisconnectAll
        | ConfigCommand::SourceRefreshFdsn { .. } => {
            return Err(format!("{} is not available yet", command_name(&cmd)));
        }
        ConfigCommand::Get { .. }
        | ConfigCommand::ImportLegacy { .. }
        | ConfigCommand::Set { .. }
        | ConfigCommand::ChannelPrefsSet { .. }
        | ConfigCommand::ClearCaches => {}
    }
    shared.config.apply(cmd).map_err(|err| err.to_string())
}

/// The command's `type`, as the page sends it.
fn command_name(cmd: &ConfigCommand) -> String {
    serde_json::to_value(cmd)
        .ok()
        .and_then(|value| value.get("type")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "this command".to_owned())
}

#[tauri::command]
pub(crate) async fn config_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: ConfigCommand,
) -> Result<ConfigView, String> {
    let shared = Arc::clone(&hub.shared);
    let caller = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || run(&shared, &caller, cmd))
        .await
        .map_err(|err| err.to_string())?
}
