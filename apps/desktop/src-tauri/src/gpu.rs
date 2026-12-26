//! Hardware acceleration: the preference is read before WebView creation so
//! platform GPU flags (WebView2 on Windows, WebKitGTK on Linux) take effect on
//! startup, plus the runtime status for Settings.
//!
//! The preference is `general.hardware_acceleration` in the settings store
//! (docs/STATE.md, "The store", docs/SETTINGS_FORMAT.md 4.1). **Before launch** the
//! store is not open yet, and opening it there would start its threads
//! before the single-instance check: [`init_startup`] reads the field with
//! `qn_store::peek` (read-only, no migrations; docs/STATE.md, "The store"), and a
//! store that does not hold it yet boots with it on. Settings changes it
//! with `set{general}` like any other field, so it reaches every window as a
//! `config` notice and applies at the next launch.

use std::path::{Path, PathBuf};

use qn_engine::ConfigStore;
use serde::Serialize;
use tauri::State;

const APP_IDENTIFIER: &str = "tw.exptech.quakeneko.desktop";
/// The section and field of the preference (docs/SETTINGS_FORMAT.md 4.1).
const GENERAL: &str = "general";
const FIELD: &str = "hardware_acceleration";

#[cfg(windows)]
const WEBVIEW2_ARGS_VAR: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";
#[cfg(windows)]
const WEBVIEW2_GPU_ON_SWITCHES: &str = "--enable-gpu-rasterization --enable-zero-copy";
#[cfg(windows)]
const WEBVIEW2_GPU_OFF_SWITCHES: &str = "--disable-gpu --disable-gpu-compositing";

static STARTUP_NOTE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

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

/// Managed runtime state for the hardware acceleration preference: what the
/// process booted with, and the store the preference lives in.
#[derive(Clone)]
pub struct GpuState {
    active: bool,
    config: ConfigStore,
}

impl GpuState {
    pub fn new(active: bool, config: ConfigStore) -> Self {
        Self { active, config }
    }

    /// The stored preference, read now: a change from another window, an
    /// import or another process is seen. A store that cannot be read
    /// reports what the process booted with.
    pub fn status(&self) -> HardwareAccelerationStatus {
        let enabled = match self.config.general() {
            Ok(general) => general.hardware_acceleration,
            Err(err) => {
                log::warn!("gpu: cannot read the hardware acceleration preference: {err}");
                self.active
            }
        };
        HardwareAccelerationStatus {
            enabled,
            active: self.active,
            restart_required: enabled != self.active,
        }
    }
}

/// What [`init_startup`] found, for the setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupGpu {
    /// What this process boots with.
    pub active: bool,
    /// The store file peeked: `<app_data_dir>/quakeneko.db`.
    pub store: Option<PathBuf>,
}

/// Resolves `<app_data_dir>/quakeneko.db` before Tauri's `App` exists:
/// Tauri's `app_data_dir` is the platform data directory joined with the
/// identifier. The setup checks that it is the file it opens.
pub fn default_store_path() -> Option<PathBuf> {
    data_base_dir().map(|base| qn_engine::shared::store_path(&base.join(APP_IDENTIFIER)))
}

/// The platform data directory, as Tauri resolves `app_data_dir`.
fn data_base_dir() -> Option<PathBuf> {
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
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg));
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|h| h.join(".local").join("share"))
    }
}

/// `general.hardware_acceleration` in the store file at `store`, read
/// without opening the store. A missing, locked or unreadable file, or a
/// missing section or field, gives `None`.
fn peek_preference(store: &Path) -> Option<bool> {
    qn_engine::peek(store, GENERAL)?.get(FIELD)?.as_bool()
}

/// The preference a launch starts with: the store's
/// `general.hardware_acceleration`, else on.
pub fn startup_preference(store: Option<&Path>) -> bool {
    store.and_then(peek_preference).unwrap_or(true)
}

/// Reads the preference before WebView creation and applies the platform
/// flags. `persist` is the windowed app; the check modes never read the
/// user's files and boot with it on.
pub fn init_startup(persist: bool) -> StartupGpu {
    let store = if persist { default_store_path() } else { None };
    let active = startup_preference(store.as_deref());
    apply_startup_flags(active);
    StartupGpu { active, store }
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
pub fn restart_app(app: tauri::AppHandle) {
    log::info!("app: restart requested");
    crate::leave::request(&app, crate::leave::Leave::Restart);
}

#[cfg(test)]
mod tests {
    use std::fs;

    use qn_engine::{ConfigCommand, Store};
    use serde_json::json;

    use super::*;
    use crate::test_support::{disk_config, temp_dir};

    fn memory_config() -> ConfigStore {
        ConfigStore::new(Store::in_memory().expect("store"))
    }

    fn set_general(config: &ConfigStore, patch: serde_json::Value) {
        config
            .apply(ConfigCommand::Set {
                section: "general".into(),
                patch: patch.as_object().cloned().expect("object"),
                base_revision: None,
            })
            .expect("set general");
    }

    /// Before launch the store is peeked: a missing store, or one without
    /// the field, gives the default (on), and a stored value wins.
    #[test]
    fn startup_peeks_the_store_and_defaults_to_on() {
        let dir = temp_dir("gpu-peek");
        let db = dir.join(qn_engine::STORE_FILENAME);

        assert!(startup_preference(None));
        assert!(startup_preference(Some(&db)), "nothing on disk");
        assert!(!db.exists(), "peeking never creates the store");

        // A store without `general` boots with it on.
        let config = disk_config(&dir);
        assert!(startup_preference(Some(&db)));
        set_general(&config, json!({ "hardware_acceleration": false }));
        assert!(!startup_preference(Some(&db)), "the store wins");
        set_general(&config, json!({ "hardware_acceleration": true }));
        assert!(startup_preference(Some(&db)));
        set_general(&config, json!({ "hardware_acceleration": false }));
        // While the store is open, as when a second launch peeks it.
        assert!(!startup_preference(Some(&db)));
        drop(config);
        assert!(!startup_preference(Some(&db)), "after it closed");
        let _ = fs::remove_dir_all(&dir);
    }
    /// The status follows `general.hardware_acceleration` in the store,
    /// whoever wrote it.
    #[test]
    fn status_follows_the_store() {
        let config = memory_config();
        let changes = config.subscribe();
        let state = GpuState::new(true, config.clone());
        assert_eq!(
            state.status(),
            HardwareAccelerationStatus {
                enabled: true,
                active: true,
                restart_required: false,
            }
        );

        // Settings' toggle: `set{general}`, sent to every window.
        set_general(&config, json!({ "hardware_acceleration": false }));
        assert_eq!(
            state.status(),
            HardwareAccelerationStatus {
                enabled: false,
                active: true,
                restart_required: true,
            }
        );
        let change = changes.try_recv().expect("one write");
        assert_eq!(change.sections, ["general"]);
        assert!(crate::notice::sends_config(&change));

        // Back to what the process booted with.
        set_general(&config, json!({ "hardware_acceleration": true }));
        assert_eq!(
            state.status(),
            HardwareAccelerationStatus {
                enabled: true,
                active: true,
                restart_required: false,
            }
        );
    }
}
