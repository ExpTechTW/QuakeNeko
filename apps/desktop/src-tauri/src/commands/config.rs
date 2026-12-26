//! `config_command{cmd}` (docs/STATE.md, "Commands"): reads and writes the settings
//! store, and runs the source commands on the live engine. The reply is the
//! new view; every window, the caller included, also gets it as a `config`
//! notice from the `qn-shared` thread.

use std::sync::Arc;

use qn_engine::{ConfigCommand, ConfigView, DiscordTarget, EngineCommand};

use super::blocking;
use crate::hub::ShellHub;
use crate::shell::Shell;

/// The only window that may write the `workspace` section.
pub(crate) const MAIN_WINDOW: &str = "main";

/// `config_command` from window `caller`: the one implementation behind the
/// Tauri command and the bridge. `live` is the live shell, whose settings
/// every window shares.
///
/// - `get`, `set`, `channel_prefs_set`, `clear_caches` and
///   the source edits (`source_upsert`, `source_remove`, `source_move`) go
///   to [`qn_engine::ConfigStore::apply`].
/// - `set{workspace}` is accepted only from the main window, so the
///   workspace has one writer.
/// - The runtime source commands go to the live engine, whichever window
///   sends them (docs/STATE.md, "The shell hub" and "Connecting sources"). They do not change the
///   settings, except `sources_apply`, which records the applied sources.
/// - `discord_test{index}` or `discord_test{url}` posts a Discord test
///   message from the live engine and waits for Discord's answer: the
///   error is the text for the user (the URL masked).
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
        ConfigCommand::DiscordTest { index, url } => {
            let target = match (url, index) {
                (Some(url), _) => DiscordTarget::Url(url),
                (None, Some(index)) => DiscordTarget::Index(index),
                (None, None) => return Err("discord_test needs index or url".to_owned()),
            };
            live.engine.discord_test(target)?;
            return live.shared.config.view().map_err(|err| err.to_string());
        }
        cmd @ (ConfigCommand::Get { .. }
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
    let live = Arc::clone(&hub.live);
    let caller = window.label().to_owned();
    blocking(move || run(&live, &caller, cmd)).await?
}
