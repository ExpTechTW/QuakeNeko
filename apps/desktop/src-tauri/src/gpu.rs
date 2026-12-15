//! Hardware acceleration: the preference is read before WebView creation so
//! platform GPU flags (WebView2 on Windows, WebKitGTK on Linux) take effect on
//! startup, plus runtime status and toggle commands for Settings.
//!
//! The preference is `general.hardware_acceleration` in the settings store
//! (docs/STATE.md P17, docs/SETTINGS_FORMAT.md 4.1). **Before launch** the
//! store is not open yet, and opening it there would start its threads
//! before the single-instance check: [`init_startup`] reads the field with
//! `qn_store::peek` (read-only, no migrations; docs/STATE.md 3.3). Until the
//! store holds it, the old `<app_config_dir>/app-prefs.json` of builds before
//! P17 decides, because the setup moves that file into the store
//! ([`move_legacy_prefs`]) only after the webview flags are set. The toggle
//! writes through `ConfigStore`, so it reaches every window as a `config`
//! notice and applies at the next launch.

use std::path::{Path, PathBuf};

use qn_engine::ConfigStore;
use qn_engine::config::GeneralSettings;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::legacy_file::{self, Moved};

/// The file builds before P17 kept the preference in.
const PREFS_FILE: &str = "app-prefs.json";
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

/// The old `app-prefs.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct AppPrefs {
    #[serde(default = "default_true")]
    hardware_acceleration: bool,
}

const fn default_true() -> bool {
    true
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

    /// Store the preference (`set{general}`) when it changes.
    pub fn set_enabled(&self, next: bool) -> Result<HardwareAccelerationStatus, String> {
        crate::commands::config::set_general_flag(&self.config, FIELD, next)?;
        Ok(self.status())
    }
}

/// What [`init_startup`] found, for the setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupGpu {
    /// What this process boots with.
    pub active: bool,
    /// The store file peeked: `<app_data_dir>/quakeneko.db`.
    pub store: Option<PathBuf>,
    /// The old `app-prefs.json`, which the setup moves into the store.
    pub legacy: Option<PathBuf>,
}

/// Resolves `<app_config_dir>/app-prefs.json` before Tauri's `App` exists.
pub fn default_prefs_path() -> Option<PathBuf> {
    config_base_dir().map(|base| base.join(APP_IDENTIFIER).join(PREFS_FILE))
}

/// Resolves `<app_data_dir>/quakeneko.db` before Tauri's `App` exists:
/// Tauri's `app_data_dir` is the platform data directory joined with the
/// identifier. The setup checks that it is the file it opens.
pub fn default_store_path() -> Option<PathBuf> {
    data_base_dir().map(|base| qn_engine::shared::store_path(&base.join(APP_IDENTIFIER)))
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

/// The old file's preference; `None` when it is missing or unreadable.
fn read_legacy_prefs(path: &Path) -> Option<bool> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_prefs(&raw).ok().map(|p| p.hardware_acceleration)
}

fn parse_prefs(text: &str) -> Result<AppPrefs, String> {
    serde_json::from_str(text).map_err(|err| err.to_string())
}

/// `general.hardware_acceleration` in the store file at `store`, read
/// without opening the store. A missing, locked or unreadable file, or a
/// missing section or field, gives `None`.
fn peek_preference(store: &Path) -> Option<bool> {
    qn_engine::peek(store, GENERAL)?.get(FIELD)?.as_bool()
}

/// The preference a launch starts with: the store's
/// `general.hardware_acceleration`; until the store holds it, the old
/// `app-prefs.json`; else on.
pub fn startup_preference(store: Option<&Path>, legacy: Option<&Path>) -> bool {
    store
        .and_then(peek_preference)
        .or_else(|| legacy.and_then(read_legacy_prefs))
        .unwrap_or(true)
}

/// Reads the preference before WebView creation and applies the platform
/// flags. `persist` is the windowed app; the check modes never read the
/// user's files and boot with it on.
pub fn init_startup(persist: bool) -> StartupGpu {
    let (store, legacy) = if persist {
        (default_store_path(), default_prefs_path())
    } else {
        (None, None)
    };
    let active = startup_preference(store.as_deref(), legacy.as_deref());
    apply_startup_flags(active);
    StartupGpu {
        active,
        store,
        legacy,
    }
}

/// Move the old `app-prefs.json` at `path` into
/// `general.hardware_acceleration` once (see [`crate::legacy_file`]). The
/// file's value is the user's last choice before P17, so it is taken.
pub fn move_legacy_prefs(config: &ConfigStore, path: &Path) -> Result<Moved, String> {
    legacy_file::move_into_store(config, path, parse_prefs, |config, name, prefs| {
        let enabled = prefs.hardware_acceleration;
        config.import_file::<GeneralSettings>(name, &format!("{FIELD}={enabled}"), |general| {
            general.hardware_acceleration = enabled;
        })
    })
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
pub async fn set_hardware_acceleration(
    state: State<'_, GpuState>,
    enabled: bool,
) -> Result<HardwareAccelerationStatus, String> {
    log::info!("gpu: hardware acceleration preference set to {enabled}");
    let gpu = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || gpu.set_enabled(enabled))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    log::info!("app: restart requested");
    app.restart();
}

#[cfg(test)]
mod tests {
    use std::fs;

    use qn_engine::{ConfigCommand, Store};
    use serde_json::json;

    use super::*;
    use crate::legacy_file::tests::{disk_config, temp_dir};

    const FIXTURE: &str = include_str!("../tests/fixtures/legacy/app-prefs.json");

    fn memory_config() -> ConfigStore {
        ConfigStore::new(Store::in_memory().expect("store"))
    }

    fn set_general(config: &ConfigStore, patch: serde_json::Value) {
        config
            .apply(ConfigCommand::Set {
                section: "general".into(),
                patch: patch.as_object().cloned().expect("object"),
            })
            .expect("set general");
    }

    /// Before launch the store is peeked: a missing store gives the default
    /// (on), a stored value wins, and until the store holds one the old
    /// `app-prefs.json` decides.
    #[test]
    fn startup_peeks_the_store_and_falls_back_to_the_old_file() {
        let dir = temp_dir("gpu-peek");
        let db = dir.join(qn_engine::STORE_FILENAME);
        let legacy = dir.join(PREFS_FILE);

        assert!(startup_preference(None, None));
        assert!(
            startup_preference(Some(&db), Some(&legacy)),
            "nothing on disk"
        );
        assert!(!db.exists(), "peeking never creates the store");

        fs::write(&legacy, FIXTURE).expect("fixture");
        assert!(
            !startup_preference(Some(&db), Some(&legacy)),
            "the old file"
        );

        // A store without `general` still defers to the old file.
        let config = disk_config(&dir);
        assert!(!startup_preference(Some(&db), Some(&legacy)));
        set_general(&config, json!({ "hardware_acceleration": true }));
        assert!(
            startup_preference(Some(&db), Some(&legacy)),
            "the store wins"
        );
        set_general(&config, json!({ "hardware_acceleration": false }));
        assert!(!startup_preference(Some(&db), None));
        // While the store is open, as when a second launch peeks it.
        assert!(!startup_preference(Some(&db), None));
        drop(config);
        assert!(!startup_preference(Some(&db), None), "after it closed");

        // An unreadable old file counts as missing.
        fs::write(&legacy, "{ broken").expect("broken");
        assert!(startup_preference(None, Some(&legacy)));
        let _ = fs::remove_dir_all(&dir);
    }

    /// The toggle writes `general.hardware_acceleration` through the store,
    /// and the status follows the store, whoever wrote it.
    #[test]
    fn the_toggle_writes_the_store_and_status_follows_it() {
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

        let updated = state.set_enabled(false).expect("save false");
        assert_eq!(
            updated,
            HardwareAccelerationStatus {
                enabled: false,
                active: true,
                restart_required: true,
            }
        );
        assert!(!config.general().expect("general").hardware_acceleration);
        let change = changes.try_recv().expect("one write");
        assert_eq!(change.sections, ["general"]);
        assert!(crate::notice::sends_config(&change));

        // The same value again writes nothing.
        let revision = config.store().revision().expect("revision");
        state.set_enabled(false).expect("again");
        assert_eq!(config.store().revision().expect("revision"), revision);

        // A change from elsewhere (`set{general}` in a window, an import).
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

    /// The old `app-prefs.json` moves into `general.hardware_acceleration`
    /// once; a broken file or an in-memory store leaves it untouched.
    #[test]
    fn migrates_the_old_prefs_file_once() {
        let dir = temp_dir("gpu-migrate");
        let legacy = dir.join(PREFS_FILE);
        fs::write(&legacy, FIXTURE).expect("fixture");

        let memory = memory_config();
        assert_eq!(move_legacy_prefs(&memory, &legacy), Ok(Moved::InMemory));
        assert_eq!(fs::read_to_string(&legacy).expect("kept"), FIXTURE);
        assert!(memory.general().expect("general").hardware_acceleration);

        let config = disk_config(&dir);
        fs::write(&legacy, "{ broken").expect("broken");
        assert!(move_legacy_prefs(&config, &legacy).is_err());
        assert_eq!(fs::read_to_string(&legacy).expect("kept"), "{ broken");
        assert_eq!(config.store().migrated(PREFS_FILE).expect("meta"), None);
        assert!(config.general().expect("general").hardware_acceleration);

        fs::write(&legacy, FIXTURE).expect("fixture");
        let renamed = dir.join("app-prefs.json.migrated");
        assert_eq!(
            move_legacy_prefs(&config, &legacy),
            Ok(Moved::Migrated {
                renamed: renamed.clone()
            })
        );
        assert!(!legacy.exists());
        assert_eq!(fs::read_to_string(&renamed).expect("renamed"), FIXTURE);
        let general = config.general().expect("general");
        assert!(!general.hardware_acceleration);
        // Only the preference: the page imports the rest of `general`.
        assert!(general.run_in_background);
        assert_eq!(
            config
                .store()
                .migrated(PREFS_FILE)
                .expect("meta")
                .as_deref(),
            Some("hardware_acceleration=false")
        );
        // The next launch peeks the migrated value with no old file left.
        let db = dir.join(qn_engine::STORE_FILENAME);
        assert!(!startup_preference(Some(&db), Some(&legacy)));
        drop(config);
        let _ = fs::remove_dir_all(&dir);
    }
}
