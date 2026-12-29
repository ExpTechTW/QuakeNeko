//! Leaving with unsaved events (docs/DESIGN.md, "Modals") or unfinished
//! tsunami simulations: a review desk or the tsunami window being closed, the
//! app quitting or restarting. The windows that would lose something, called
//! desks here, are asked first (`close_requested`); each answers through
//! `answer_close`, and what the user wanted goes on once all of them have
//! closed. A desk whose page crashed or hangs does not take the question;
//! asked again after a while, it closes without ([`crate::shell::Shell::ask`]).

use std::sync::Arc;

use tauri::{AppHandle, Manager};

use crate::hub::ShellHub;
use crate::updater;
use crate::window::bring_to_front;

/// What waits for the desks' answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    Quit,
    Restart,
    /// Restart to install the staged update.
    Update,
}

/// The desks still to answer before `what`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Leaving {
    pub(crate) what: Leave,
    pub(crate) asked: Vec<String>,
}

/// Quits or restarts, after the review desks with unsaved changes agreed.
pub(crate) fn request(app: &AppHandle, what: Leave) {
    let asked = app
        .try_state::<Arc<ShellHub>>()
        .map(|hub| hub.ask_before(what))
        .unwrap_or_default();
    if asked.is_empty() {
        go(app, what);
        return;
    }
    log::info!("app: {what:?} waits for unsaved changes in {asked:?}");
    for win in asked.iter().filter_map(|l| app.get_webview_window(l)) {
        bring_to_front(&win);
    }
}

/// Goes on with what waited for the desk `label`, now closed, when it was
/// the last one. The others are looked at again: one may have been edited,
/// or opened, since.
pub(crate) fn desk_closed(app: &AppHandle, label: &str) {
    if let Some(what) = app
        .try_state::<Arc<ShellHub>>()
        .and_then(|hub| hub.answered(label))
    {
        request(app, what);
    }
}

fn go(app: &AppHandle, what: Leave) {
    log::info!("app: {what:?}");
    match what {
        Leave::Quit => app.exit(0),
        Leave::Restart => {
            updater::mark_restart_hidden(app);
            app.restart();
        }
        Leave::Update => {
            updater::mark_restart_hidden(app);
            crate::shutdown_shell(app);
            app.restart();
        }
    }
}

/// Puts an item of ours in the place of the macOS app menu's Quit (⌘Q): the
/// system's own ends the process without asking anyone.
#[cfg(target_os = "macos")]
pub(crate) fn guard_menu_quit(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    const QUIT: &str = "app-quit";
    let menu = Menu::default(app.handle())?;
    let entries = menu.items()?;
    let Some(app_menu) = entries.first().and_then(|entry| entry.as_submenu()) else {
        return Ok(());
    };
    let items = app_menu.items()?;
    let Some(system) = items.last().and_then(|item| item.as_predefined_menuitem()) else {
        return Ok(());
    };
    let ours = MenuItem::with_id(app, QUIT, system.text()?, true, Some("Cmd+Q"))?;
    app_menu.remove_at(items.len() - 1)?;
    app_menu.append(&ours)?;
    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        if event.id().as_ref() == QUIT {
            request(app, Leave::Quit);
        }
    });
    Ok(())
}
