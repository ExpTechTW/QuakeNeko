//! Main-window background lifecycle, Dock visibility, and foreground popup
//! helpers (patterned after TREM-Lite).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread;

use qn_engine::SharedState;
use tauri::{Manager, State, WebviewWindow};

use crate::commands::config::set_general_flag;
use crate::hub::ShellHub;

/// The section and field the flag follows (docs/SETTINGS_FORMAT.md 4.1).
const GENERAL: &str = "general";
const RUN_IN_BACKGROUND: &str = "run_in_background";

/// Whether closing the main window hides it to the system tray instead of
/// exiting: `general.run_in_background` (docs/STATE.md P17). The windowed
/// app starts from the stored value and follows every change of it
/// ([`Self::follow`]); the check modes, which have no tray, leave it off.
/// A clone shares the flag.
#[derive(Clone)]
pub struct BackgroundState {
    enabled: Arc<AtomicBool>,
}

impl BackgroundState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Take the stored `general.run_in_background` now, then follow each
    /// change of the `general` section from then on: `set{general}` from any
    /// window, [`set_background_run`], an import, or another process on the
    /// same store (docs/STATE.md 3.5). The `qn-background` thread holds
    /// `shared` weakly and ends with the store.
    pub fn follow(&self, shared: &Arc<SharedState>) {
        // Subscribed before the first read, so no change falls between.
        let changes = shared.config.subscribe();
        follow_general(&self.enabled, shared);
        let enabled = Arc::clone(&self.enabled);
        let weak: Weak<SharedState> = Arc::downgrade(shared);
        let spawned = thread::Builder::new()
            .name("qn-background".into())
            .spawn(move || {
                while let Ok(change) = changes.recv() {
                    let mut general = change.sections.iter().any(|s| s == GENERAL);
                    // One read for a burst of commits.
                    while let Ok(more) = changes.try_recv() {
                        general |= more.sections.iter().any(|s| s == GENERAL);
                    }
                    if !general {
                        continue;
                    }
                    let Some(shared) = weak.upgrade() else {
                        break;
                    };
                    follow_general(&enabled, &shared);
                }
            });
        if let Err(err) = spawned {
            log::warn!("window: cannot follow the run-in-background setting: {err}");
        }
    }
}

/// Set `enabled` to the stored `general.run_in_background`. A store that
/// cannot be read leaves it as it is.
fn follow_general(enabled: &AtomicBool, shared: &SharedState) {
    match shared.config.general() {
        Ok(general) => {
            let next = general.run_in_background;
            if enabled.swap(next, Ordering::Relaxed) != next {
                log::info!("window: background running = {next}");
            }
        }
        Err(err) => log::warn!("window: cannot read the run-in-background setting: {err}"),
    }
}

fn main_window(app: &tauri::AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

/// On macOS, toggles the Dock icon via `ActivationPolicy`: hidden while closed
/// to the menu-bar tray (`Accessory`), visible whenever the main window is shown
/// (`Regular`).
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
pub fn set_dock(app: &tauri::AppHandle, visible: bool) {
    #[cfg(target_os = "macos")]
    {
        let policy = if visible {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        if let Err(err) = app.set_activation_policy(policy) {
            log::warn!(
                "window: set_activation_policy({}) failed: {err}",
                if visible { "regular" } else { "accessory" }
            );
        }
    }
}

/// Hides the main window into the system tray (and removes the macOS Dock icon).
pub fn hide_main(app: &tauri::AppHandle) {
    if let Some(w) = main_window(app) {
        let _ = w.hide();
    }
    set_dock(app, false);
}

/// Brings the main window to the foreground: restores macOS Dock presence,
/// unminimizes, shows, and focuses.
pub fn focus_main(app: &tauri::AppHandle) {
    set_dock(app, true);
    if let Some(w) = main_window(app) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Brings the main window to the foreground from background/minimized state.
#[tauri::command]
pub fn window_focus(app: tauri::AppHandle) {
    log::info!("window: foreground requested");
    focus_main(&app);
}

/// Requests user attention (flashes taskbar / bounces Dock icon).
#[tauri::command]
pub fn window_request_attention(app: tauri::AppHandle, critical: bool) {
    if let Some(w) = main_window(&app) {
        let kind = Some(if critical {
            tauri::UserAttentionType::Critical
        } else {
            tauri::UserAttentionType::Informational
        });
        let _ = w.request_user_attention(kind);
    }
}

/// Stores whether closing the main window keeps QuakeNeko running in the
/// tray: `general.run_in_background`, which [`BackgroundState`] follows
/// (docs/STATE.md P17). Until P18 the page sends its value on every mount;
/// an unchanged value writes nothing. A store that cannot be written (one
/// from a newer build) still honours the choice for this session.
#[tauri::command]
pub async fn set_background_run(
    hub: State<'_, Arc<ShellHub>>,
    state: State<'_, BackgroundState>,
    enabled: bool,
) -> Result<(), String> {
    let config = hub.shared.config.clone();
    let background = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        set_general_flag(&config, RUN_IN_BACKGROUND, enabled)
            .map(|_| ())
            .inspect_err(|err| {
                log::warn!("window: cannot store run_in_background={enabled}: {err}");
                background.set_enabled(enabled);
            })
    })
    .await
    .map_err(|err| err.to_string())?
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use qn_engine::{ClockSpec, ConfigCommand};
    use serde_json::json;

    use super::*;

    fn set_run_in_background(shared: &SharedState, value: bool) {
        shared
            .config
            .apply(ConfigCommand::Set {
                section: GENERAL.into(),
                patch: json!({ RUN_IN_BACKGROUND: value })
                    .as_object()
                    .cloned()
                    .expect("object"),
            })
            .expect("set general");
    }

    #[track_caller]
    fn wait_for(state: &BackgroundState, want: bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.is_enabled() != want {
            assert!(
                Instant::now() < deadline,
                "background running stayed {}",
                !want
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The flag starts from `general.run_in_background` and follows each
    /// change of it at runtime, whoever writes it; other sections leave it
    /// alone.
    #[test]
    fn background_state_follows_general_run_in_background() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("shared");
        let state = BackgroundState::new(false);
        state.follow(&shared);
        assert!(state.is_enabled(), "the default is on");

        set_run_in_background(&shared, false);
        wait_for(&state, false);
        // The command's helper: `set{general}` with one field.
        assert!(set_general_flag(&shared.config, RUN_IN_BACKGROUND, true).expect("set"));
        wait_for(&state, true);
        // An unchanged value writes nothing.
        let revision = shared.store.revision().expect("revision");
        assert!(!set_general_flag(&shared.config, RUN_IN_BACKGROUND, true).expect("same"));
        assert_eq!(shared.store.revision().expect("revision"), revision);

        // Another section, then `general` again: only `general` matters.
        shared
            .config
            .apply(ConfigCommand::Set {
                section: "map".into(),
                patch: json!({ "show_labels": false })
                    .as_object()
                    .cloned()
                    .expect("object"),
            })
            .expect("set map");
        set_run_in_background(&shared, false);
        wait_for(&state, false);
        assert!(!shared.config.general().expect("general").run_in_background);
    }

    /// A value stored before start (the last session's) is the first one.
    #[test]
    fn background_state_starts_from_the_stored_value() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("shared");
        set_run_in_background(&shared, false);
        let state = BackgroundState::new(true);
        state.follow(&shared);
        assert!(!state.is_enabled());
        set_run_in_background(&shared, true);
        wait_for(&state, true);
    }
}
