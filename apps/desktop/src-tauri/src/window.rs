//! Main-window background lifecycle, Dock visibility, and foreground popup
//! helpers (patterned after TREM-Lite).

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, State, WebviewWindow};

/// Shared flag controlling whether closing the main window hides it to the
/// system tray instead of exiting.
pub struct BackgroundState {
    enabled: AtomicBool,
}

impl BackgroundState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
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

/// Hides the main window to the background tray.
#[tauri::command]
pub fn window_hide(app: tauri::AppHandle) {
    log::info!("window: hide requested");
    hide_main(&app);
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

/// Updates whether closing the main window keeps QuakeNeko running in the tray.
#[tauri::command]
pub fn set_background_run(state: State<'_, BackgroundState>, enabled: bool) {
    log::info!("window: background running = {enabled}");
    state.set_enabled(enabled);
}
