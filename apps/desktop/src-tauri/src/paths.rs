//! Log and event directories, and opening a directory in the file manager.

use std::path::{Path, PathBuf};

use tauri::Manager;

use crate::modes::Mode;

pub(crate) fn open_in_file_manager(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(dir);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(dir);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(dir);
        c
    };
    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("open {}: {err}", dir.display()))
}

/// Platform log directory (`~/Library/Logs/<id>` on macOS, `%LOCALAPPDATA%\<id>\logs`
/// on Windows, `$XDG_DATA_HOME/<id>/logs` on Linux), with `QN_LOG_DIR` override.
/// Check modes write into a temporary directory so automated runs never pollute user logs.
pub(crate) fn resolve_log_dir(app: &tauri::App, mode: Mode) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("QN_LOG_DIR") {
        return Some(PathBuf::from(dir));
    }
    match mode {
        Mode::Normal | Mode::Manual => app.path().app_log_dir().ok().or_else(|| {
            app.path()
                .document_dir()
                .ok()
                .map(|dir| dir.join("QuakeNeko").join("logs"))
        }),
        Mode::Smoke | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
            Some(std::env::temp_dir().join(format!("quakeneko-logs-{}", std::process::id())))
        }
    }
}

/// `Documents/QuakeNeko/events`. The check modes never write the user's folder:
/// they save into a temporary one, or `QN_EVENTS_DIR` when it is set.
pub(crate) fn events_dir(app: &tauri::App, mode: Mode) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("QN_EVENTS_DIR") {
        return Some(PathBuf::from(dir));
    }
    match mode {
        Mode::Normal | Mode::Manual => app
            .path()
            .document_dir()
            .ok()
            .map(|dir| dir.join("QuakeNeko").join("events")),
        Mode::Smoke | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
            Some(std::env::temp_dir().join(format!("quakeneko-events-{}", std::process::id())))
        }
    }
}
