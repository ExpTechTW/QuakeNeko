//! The process log: frontend reports, the log folder and the recent entries.

use crate::logging;
use crate::paths::open_in_file_manager;

/// Reports a frontend failure in the process log; the page has no console of its own.
#[tauri::command]
pub(crate) fn frontend_log(level: String, message: String) {
    if logging::active_dir().is_some() {
        logging::record_frontend(&level, &message);
    } else {
        eprintln!("[frontend {level}] {message}");
    }
}

#[tauri::command]
pub(crate) fn log_dir() -> Option<String> {
    logging::active_dir().map(|dir| dir.display().to_string())
}

#[tauri::command]
pub(crate) fn open_log_dir() -> Result<(), String> {
    let Some(dir) = logging::active_dir() else {
        return Err("log directory is not configured".into());
    };
    std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    open_in_file_manager(dir)
}

#[tauri::command]
pub(crate) fn log_entries() -> Vec<logging::LogEntry> {
    logging::recent_entries()
}

#[tauri::command]
pub(crate) fn log_clear() {
    logging::clear_recent();
}
