//! The log, manual, helicorder and analysis windows.

use std::sync::Arc;

use serde_json::json;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use crate::hub::{LOG_WINDOW, ShellHub};
use crate::review::{DeskChoice, EventRef, choose_desk};
use crate::version;

#[tauri::command]
pub(crate) async fn open_log_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(LOG_WINDOW) {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let url = WebviewUrl::App("index.html".into());
    let init_script = format!(
        "window.__QN_WINDOW_PARAMS__ = {};",
        json!({ "mode": "log" })
    );
    let title = format!(
        "QuakeNeko • {} — Log",
        version::label(env!("CARGO_PKG_VERSION"))
    );
    let win = WebviewWindowBuilder::new(&app, LOG_WINDOW, url)
        .title(&title)
        .inner_size(940.0, 560.0)
        .min_inner_size(480.0, 320.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| err.to_string())?;
    // Its page follows the live shell's notices (`subscribe_events`).
    let hub = Arc::clone(app.state::<Arc<ShellHub>>().inner());
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            hub.log_window_closed();
        }
    });
    Ok(())
}

/// Opens a manual window, the review desk (docs/UI_REDESIGN.md 3.2).
///
/// With `event` (a [`EventRef`]), an open review desk without unsaved
/// changes is focused and handed the reference (a `review` notice to that
/// window only) instead of opening a second one; otherwise a new window
/// opens with the reference in its init params (`event`). Without one, a
/// new window opens on `tab` and the `t0`–`t1` range, as before. Returns
/// the window's label.
#[tauri::command]
pub(crate) async fn open_manual_window(
    app: tauri::AppHandle,
    hub: tauri::State<'_, Arc<ShellHub>>,
    tab: Option<String>,
    t0: Option<f64>,
    t1: Option<f64>,
    event: Option<serde_json::Value>,
) -> Result<String, String> {
    let event = match event {
        None | Some(serde_json::Value::Null) => None,
        Some(raw) => Some(EventRef::parse(&raw)?),
    };
    if let Some(reference) = &event
        && let DeskChoice::Reuse(label) = choose_desk(true, &hub.manual_desks())
        && let Some(win) = app.get_webview_window(&label)
    {
        hub.shell_for(&label)?.hand_off(&label, reference.notice());
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(label);
    }
    let (label, _) = hub.create_manual_shell()?;
    // A reference is reviewed on the history source.
    let tab_val = if event.is_some() {
        Some("history".to_string())
    } else {
        tab.filter(|t| t == "file" || t == "history")
    };
    let valid_range = match (t0, t1) {
        (Some(a), Some(b)) if a.is_finite() && b.is_finite() && b > a => Some((a, b)),
        _ => None,
    };
    let init_payload = json!({
        "mode": "manual",
        "tab": tab_val,
        "t0": valid_range.map(|(a, _)| a),
        "t1": valid_range.map(|(_, b)| b),
        "event": event,
    });
    let init_script = format!("window.__QN_WINDOW_PARAMS__ = {init_payload};");
    // Use plain `index.html` without a query string so Windows WebView2 / embedded
    // asset resolution never treats `?mode=...` as part of the filename.
    let url = WebviewUrl::App("index.html".into());
    let title = format!(
        "QuakeNeko • {} — Manual",
        version::label(env!("CARGO_PKG_VERSION"))
    );
    let win = WebviewWindowBuilder::new(&app, &label, url)
        .title(&title)
        .inner_size(1200.0, 780.0)
        .min_inner_size(320.0, 220.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| {
            hub.remove_file_shell(&label);
            err.to_string()
        })?;
    let hub_ref = Arc::clone(hub.inner());
    let close_label = label.clone();
    let app_for_close = app.clone();
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            for heli_child in hub_ref.take_child_helicorders(&close_label) {
                if let Some(child) = app_for_close.get_webview_window(&heli_child) {
                    let _ = child.close();
                }
            }
            hub_ref.remove_file_shell(&close_label);
        }
    });
    Ok(label)
}

#[tauri::command]
pub(crate) async fn open_helicorder_window(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: Option<String>,
) -> Result<String, String> {
    let (heli_label, owner) = hub.register_helicorder(window.label())?;
    let nslc_clean = nslc.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let source_kind = if owner == "main" { "live" } else { "manual" };
    let init_payload = json!({
        "mode": "helicorder",
        "nslc": nslc_clean,
        "source": source_kind,
        "viewportId": heli_label,
    });
    let init_script = format!("window.__QN_WINDOW_PARAMS__ = {init_payload};");
    let url = WebviewUrl::App("index.html".into());
    let title = format!(
        "QuakeNeko • {} — Helicorder",
        version::label(env!("CARGO_PKG_VERSION"))
    );
    let win = WebviewWindowBuilder::new(&app, &heli_label, url)
        .title(&title)
        .inner_size(1120.0, 680.0)
        .min_inner_size(600.0, 380.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| {
            hub.unregister_helicorder(&heli_label);
            err.to_string()
        })?;
    let hub_ref = Arc::clone(hub.inner());
    let close_label = heli_label.clone();
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            if let Ok(shell) = hub_ref.shell_for(&close_label) {
                shell.unsubscribe_window(&close_label);
                let _ = shell.remove_viewport(close_label.clone());
            }
            hub_ref.unregister_helicorder(&close_label);
        }
    });
    Ok(heli_label)
}

#[tauri::command]
pub(crate) async fn open_analysis_window(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    nslc: String,
    t0: Option<f64>,
    t1: Option<f64>,
) -> Result<String, String> {
    let nslc_clean = nslc.trim().to_string();
    if nslc_clean.is_empty() {
        return Err("channel NSLC is required".into());
    }
    let (label, owner) = hub.register_analysis(window.label())?;
    let source_kind = if owner == "main" { "live" } else { "manual" };
    let init_payload = json!({
        "mode": "analysis",
        "nslc": nslc_clean,
        "t0": t0,
        "t1": t1,
        "source": source_kind,
    });
    let init_script = format!("window.__QN_WINDOW_PARAMS__ = {init_payload};");
    let url = WebviewUrl::App("index.html".into());
    let title = format!(
        "QuakeNeko • {} — {} Analysis",
        version::label(env!("CARGO_PKG_VERSION")),
        nslc_clean
    );
    let win = WebviewWindowBuilder::new(&app, &label, url)
        .title(&title)
        .inner_size(1280.0, 860.0)
        .min_inner_size(760.0, 520.0)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(&init_script)
        .build()
        .map_err(|err| {
            hub.unregister_helicorder(&label);
            err.to_string()
        })?;
    let hub_ref = Arc::clone(hub.inner());
    let close_label = label.clone();
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            hub_ref.unregister_helicorder(&close_label);
        }
    });
    Ok(label)
}
