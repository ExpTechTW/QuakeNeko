//! Hardware acceleration preference persisted before WebView creation so
//! platform GPU flags (WebView2 on Windows, WebKitGTK on Linux) take effect on
//! startup, plus runtime status and toggle commands for Settings.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::State;

const PREFS_FILE: &str = "app-prefs.json";
const APP_IDENTIFIER: &str = "tw.exptech.quakeneko.desktop";

#[cfg(windows)]
const WEBVIEW2_ARGS_VAR: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";
#[cfg(windows)]
const WEBVIEW2_GPU_ON_SWITCHES: &str = "--enable-gpu-rasterization --enable-zero-copy";
#[cfg(windows)]
const WEBVIEW2_GPU_OFF_SWITCHES: &str = "--disable-gpu --disable-gpu-compositing";

static STARTUP_NOTE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct AppPrefs {
    #[serde(default = "default_true")]
    hardware_acceleration: bool,
}

const fn default_true() -> bool {
    true
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            hardware_acceleration: true,
        }
    }
}

/// Status returned to the frontend Settings pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HardwareAccelerationStatus {
    /// Persisted preference (what the next launch will use).
    pub enabled: bool,
    /// What the current process actually booted with.
    pub active: bool,
    /// True when `enabled != active` and a restart is needed to fully apply.
    pub restart_required: bool,
}

/// Managed runtime state for the hardware acceleration preference.
pub struct GpuState {
    path: Option<PathBuf>,
    active: bool,
    enabled: Mutex<bool>,
}

impl GpuState {
    pub fn new(path: Option<PathBuf>, active: bool) -> Self {
        Self {
            path,
            active,
            enabled: Mutex::new(active),
        }
    }

    pub fn status(&self) -> HardwareAccelerationStatus {
        let enabled = *self.enabled.lock().unwrap_or_else(|e| e.into_inner());
        HardwareAccelerationStatus {
            enabled,
            active: self.active,
            restart_required: enabled != self.active,
        }
    }

    pub fn set_enabled(&self, next: bool) -> Result<HardwareAccelerationStatus, String> {
        {
            let mut guard = self.enabled.lock().unwrap_or_else(|e| e.into_inner());
            *guard = next;
        }
        if let Some(path) = &self.path {
            save_prefs(
                path,
                &AppPrefs {
                    hardware_acceleration: next,
                },
            )?;
        }
        Ok(self.status())
    }
}

/// Resolves `<app_config_dir>/app-prefs.json` before Tauri's `App` exists.
pub fn default_prefs_path() -> Option<PathBuf> {
    config_base_dir().map(|base| base.join(APP_IDENTIFIER).join(PREFS_FILE))
}

fn config_base_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join("Library").join("Application Support"))
    }
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(PathBuf::from)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join(".config"))
    }
}

fn load_prefs(path: &Path) -> AppPrefs {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AppPrefs>(&raw).ok())
        .unwrap_or_default()
}

fn save_prefs(path: &Path, prefs: &AppPrefs) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("create config dir {}: {err}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(prefs).map_err(|err| err.to_string())?;
    std::fs::write(path, json).map_err(|err| format!("write {}: {err}", path.display()))
}

/// Loads the persisted preference (default `true`) and applies platform
/// environment variables before WebView creation.
pub fn init_startup(persist: bool) -> (Option<PathBuf>, bool) {
    let path = if persist { default_prefs_path() } else { None };
    let enabled = path
        .as_deref()
        .is_none_or(|p| load_prefs(p).hardware_acceleration);
    apply_startup_flags(enabled);
    (path, enabled)
}

fn apply_startup_flags(enabled: bool) {
    #[cfg(target_os = "macos")]
    {
        let _ = STARTUP_NOTE.set(if enabled {
            "hardware acceleration enabled (Metal / WebGL2 high-performance)".into()
        } else {
            "hardware acceleration disabled (low-power WebGL2 preference)".into()
        });
    }

    #[cfg(windows)]
    {
        let switches = if enabled {
            WEBVIEW2_GPU_ON_SWITCHES
        } else {
            WEBVIEW2_GPU_OFF_SWITCHES
        };
        let next = match std::env::var(WEBVIEW2_ARGS_VAR) {
            Ok(existing) if existing.contains(switches) => None,
            Ok(existing) if !existing.trim().is_empty() => Some(format!("{existing} {switches}")),
            _ => Some(switches.to_string()),
        };
        if let Some(args) = &next {
            // SAFETY: invoked at process startup before spawning threads or WebViews.
            unsafe {
                std::env::set_var(WEBVIEW2_ARGS_VAR, args);
            }
        }
        let _ = STARTUP_NOTE.set(format!(
            "hardware acceleration {} (WebView2: {switches})",
            if enabled { "enabled" } else { "disabled" }
        ));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if !enabled {
            // SAFETY: invoked at process startup before GTK / WebKitGTK init.
            unsafe {
                std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
                std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            }
        }
        let _ = STARTUP_NOTE.set(if enabled {
            "hardware acceleration enabled (WebKitGTK GPU compositing)".into()
        } else {
            "hardware acceleration disabled (WEBKIT_DISABLE_COMPOSITING_MODE=1)".into()
        });
    }
}

/// Logs the startup hardware-acceleration state once the logger is active.
pub fn log_state() {
    if let Some(note) = STARTUP_NOTE.get() {
        log::info!("gpu: {note}");
    }
}

#[tauri::command]
pub fn get_hardware_acceleration(state: State<'_, GpuState>) -> HardwareAccelerationStatus {
    state.status()
}

#[tauri::command]
pub fn set_hardware_acceleration(
    state: State<'_, GpuState>,
    enabled: bool,
) -> Result<HardwareAccelerationStatus, String> {
    log::info!("gpu: hardware acceleration preference set to {enabled}");
    state.set_enabled(enabled)
}

#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    log::info!("app: restart requested");
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_enabled_and_round_trips_on_disk() {
        let dir = std::env::temp_dir().join(format!("qn-gpu-test-{}", std::process::id()));
        let path = dir.join(PREFS_FILE);
        let _ = std::fs::remove_dir_all(&dir);

        assert!(load_prefs(&path).hardware_acceleration);

        let state = GpuState::new(Some(path.clone()), true);
        assert_eq!(
            state.status(),
            HardwareAccelerationStatus {
                enabled: true,
                active: true,
                restart_required: false,
            }
        );

        let updated = state.set_enabled(false).expect("save false");
        assert_eq!(
            updated,
            HardwareAccelerationStatus {
                enabled: false,
                active: true,
                restart_required: true,
            }
        );
        assert!(!load_prefs(&path).hardware_acceleration);

        let back = state.set_enabled(true).expect("save true");
        assert_eq!(
            back,
            HardwareAccelerationStatus {
                enabled: true,
                active: true,
                restart_required: false,
            }
        );
        assert!(load_prefs(&path).hardware_acceleration);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
