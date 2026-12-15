//! `config_command{cmd}` (docs/STATE.md 3.5): reads and writes the settings
//! store, and runs the source commands on the live engine. The reply is the
//! new view; every window, the caller included, also gets it as a `config`
//! notice from the `qn-shared` thread.

use std::sync::Arc;

use qn_engine::{ConfigCommand, ConfigStore, ConfigView, EngineCommand};

use crate::hub::ShellHub;
use crate::shell::Shell;

/// The only window that may write the `workspace` section.
pub(crate) const MAIN_WINDOW: &str = "main";

/// `config_command` from window `caller`: the one implementation behind the
/// Tauri command and the bridge. `live` is the live shell, whose settings
/// every window shares.
///
/// - `get`, `import_legacy`, `set`, `channel_prefs_set`, `clear_caches` and
///   the source edits (`source_upsert`, `source_remove`, `source_move`) go
///   to [`qn_engine::ConfigStore::apply`].
/// - `set{workspace}` is accepted only from the main window, so the
///   workspace has one writer.
/// - The runtime source commands go to the live engine, whichever window
///   sends them (docs/STATE.md D1, P9). They do not change the settings,
///   except `sources_apply`, which records the applied sources.
pub(crate) fn run(live: &Shell, caller: &str, cmd: ConfigCommand) -> Result<ConfigView, String> {
    let runtime = match cmd {
        ConfigCommand::Set { ref section, .. }
            if section == "workspace" && caller != MAIN_WINDOW =>
        {
            return Err(format!(
                "only the main window can change the workspace, not {caller}"
            ));
        }
        ConfigCommand::SourcesApply => EngineCommand::ApplySources,
        ConfigCommand::SourceConnect { id } => {
            let view = live.shared.config.view().map_err(|err| err.to_string())?;
            match view.sources.iter().find(|s| s.id == id) {
                Some(source) if source.enabled => EngineCommand::ConnectSource { id },
                Some(_) => return Err(format!("source {id:?} is disabled")),
                None => return Err(format!("there is no source {id:?}")),
            }
        }
        ConfigCommand::SourceDisconnect { id } => EngineCommand::DisconnectSource { id },
        ConfigCommand::SourcesConnectAll => EngineCommand::ConnectAllSources,
        ConfigCommand::SourcesDisconnectAll => EngineCommand::Disconnect,
        ConfigCommand::SourceRefreshFdsn { id } => EngineCommand::RefreshSourceFdsn(id),
        cmd @ (ConfigCommand::Get { .. }
        | ConfigCommand::ImportLegacy { .. }
        | ConfigCommand::Set { .. }
        | ConfigCommand::ChannelPrefsSet { .. }
        | ConfigCommand::SourceUpsert { .. }
        | ConfigCommand::SourceRemove { .. }
        | ConfigCommand::SourceMove { .. }
        | ConfigCommand::ClearCaches) => {
            return live.shared.config.apply(cmd).map_err(|err| err.to_string());
        }
    };
    live.send(runtime)?;
    live.shared.config.view().map_err(|err| err.to_string())
}

#[tauri::command]
pub(crate) async fn config_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: ConfigCommand,
) -> Result<ConfigView, String> {
    let live = hub.live();
    let caller = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || run(&live, &caller, cmd))
        .await
        .map_err(|err| err.to_string())?
}

/// Store one boolean field of `general` with `set{general}`, for the shell's
/// own toggles (`run_in_background`, `hardware_acceleration`; docs/STATE.md
/// P17). Nothing is written when the field already holds `value`, so a
/// window that repeats it does not bump the revision or send a `config`
/// notice. Returns whether it wrote.
pub(crate) fn set_general_flag(
    config: &ConfigStore,
    field: &str,
    value: bool,
) -> Result<bool, String> {
    let general = config.general().map_err(|err| err.to_string())?;
    let current = serde_json::to_value(&general)
        .ok()
        .and_then(|v| v.get(field).and_then(serde_json::Value::as_bool));
    if current == Some(value) {
        return Ok(false);
    }
    let mut patch = serde_json::Map::new();
    patch.insert(field.to_owned(), serde_json::Value::Bool(value));
    config
        .apply(ConfigCommand::Set {
            section: "general".into(),
            patch,
        })
        .map(|_| true)
        .map_err(|err| err.to_string())
}
