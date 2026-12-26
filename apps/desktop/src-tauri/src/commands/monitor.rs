//! `monitor_command{cmd}`: the auto monitor, on the live engine from any
//! window (docs/STATE.md, "Commands").

use std::sync::Arc;

use crate::hub::ShellHub;
use crate::intents::MonitorCommand;
use crate::shell::Shell;

/// `monitor_command` on `live`: the one implementation behind the Tauri
/// command and the bridge.
///
/// `monitor_configure` is validated and stored in the settings' `monitor`
/// section first, so the store only ever holds settings the engine
/// accepts and every window sees them in its `config` notice. Only then is
/// the stored form (station codes trimmed, upper-cased, deduplicated) sent
/// to the engine. A refused one changes nothing and reaches no engine
/// (docs/STATE.md, "Commands"). The other commands go straight to the engine;
/// `monitor_replay` only when `allow_replay` (the bridge and the harness).
pub(crate) fn run(live: &Shell, cmd: MonitorCommand, allow_replay: bool) -> Result<(), String> {
    let cmd = match cmd {
        MonitorCommand::Configure(settings) => {
            let view = live
                .shared
                .config
                .set_monitor(settings)
                .map_err(|err| err.to_string())?;
            MonitorCommand::Configure(view.monitor)
        }
        other => other,
    };
    live.monitor_command(cmd, allow_replay)
}

/// The windowed app's `monitor_command`: from any window to the live shell;
/// `monitor_replay` is refused.
#[tauri::command]
pub(crate) fn monitor_command(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: MonitorCommand,
) -> Result<(), String> {
    hub.monitor_command(window.label(), cmd)
}
