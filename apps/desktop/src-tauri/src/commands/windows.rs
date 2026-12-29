//! The log, manual, helicorder, analysis and tsunami windows.

use std::sync::Arc;

use qn_engine::TsunamiPrefill;
use serde_json::{Value, json};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use super::blocking;
use crate::hub::{LOG_WINDOW, ShellHub, TSUNAMI_WINDOW};
use crate::leave;
use crate::review::{DeskChoice, EventRef, choose_desk};
use crate::version;
use crate::window::bring_to_front;

/// The title of a child window: the app, its version and `what`.
fn window_title(what: &str) -> String {
    format!(
        "QuakeNeko • {} — {what}",
        version::label(env!("CARGO_PKG_VERSION"))
    )
}

/// The script that hands a child window's page its parameters.
fn params_script(params: &Value) -> String {
    format!("window.__QN_WINDOW_PARAMS__ = {params};")
}

/// Opens a resizable child window `label` on the page, titled `what`
/// ([`window_title`]), whose page reads `params` as its window parameters.
/// `size` and `min_size` are logical width and height.
fn child_window(
    app: &tauri::AppHandle,
    label: &str,
    what: &str,
    params: &Value,
    size: (f64, f64),
    min_size: (f64, f64),
) -> Result<WebviewWindow, String> {
    // Use plain `index.html` without a query string so Windows WebView2 / embedded
    // asset resolution never treats `?mode=...` as part of the filename.
    let url = WebviewUrl::App("index.html".into());
    WebviewWindowBuilder::new(app, label, url)
        .title(window_title(what))
        .inner_size(size.0, size.1)
        .min_inner_size(min_size.0, min_size.1)
        .resizable(true)
        .background_color(tauri::window::Color(10, 12, 14, 255))
        .initialization_script(params_script(params))
        .build()
        .map_err(|err| err.to_string())
}

/// Runs `closed` once `win` is gone.
fn on_destroyed(win: &WebviewWindow, closed: impl Fn() + Send + 'static) {
    win.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            closed();
        }
    });
}

/// Tells the hub once `win`, the log window or a child window, is gone.
fn forget_when_closed(win: &WebviewWindow, hub: &Arc<ShellHub>) {
    let (hub, label) = (Arc::clone(hub), win.label().to_string());
    on_destroyed(win, move || hub.window_closed(&label));
}

/// Keeps `win` open while its page asks the user about what would be lost
/// ([`ShellHub::ask_desk`]).
fn ask_before_closing(win: &WebviewWindow, hub: &Arc<ShellHub>) {
    let (hub, label) = (Arc::clone(hub), win.label().to_string());
    win.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event
            && hub.ask_desk(&label)
        {
            api.prevent_close();
        }
    });
}

#[tauri::command]
pub(crate) async fn open_log_window(
    app: tauri::AppHandle,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(LOG_WINDOW) {
        bring_to_front(&existing);
        return Ok(());
    }
    let win = child_window(
        &app,
        LOG_WINDOW,
        "Log",
        &json!({ "mode": "log" }),
        (940.0, 560.0),
        (480.0, 320.0),
    )?;
    // Its page follows the live shell's notices (`subscribe_events`).
    forget_when_closed(&win, &hub);
    Ok(())
}

/// Opens a manual window, the review desk (docs/DESIGN.md, "Manual window").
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
        bring_to_front(&win);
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
    let win = child_window(
        &app,
        &label,
        "Manual",
        &init_payload,
        (1200.0, 780.0),
        (320.0, 220.0),
    )
    .inspect_err(|_| hub.remove_file_shell(&label))?;
    ask_before_closing(&win, &hub);
    let hub_ref = Arc::clone(hub.inner());
    let close_label = label.clone();
    on_destroyed(&win, move || {
        for child in hub_ref.take_children(&close_label) {
            if let Some(child) = app.get_webview_window(&child) {
                let _ = child.close();
            }
        }
        hub_ref.remove_file_shell(&close_label);
        leave::desk_closed(&app, &close_label);
    });
    Ok(label)
}

/// The answer of a review desk or the tsunami window to `close_requested`
/// ([`leave`]): true closes its window, false keeps it, and so the app. None:
/// the page took the question and asks the user.
#[tauri::command]
pub(crate) fn answer_close(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    close: Option<bool>,
) -> Result<(), String> {
    if !window.label().starts_with("manual-") && window.label() != TSUNAMI_WINDOW {
        return Err(format!("{} is not asked before it closes", window.label()));
    }
    match close {
        None => hub.shell_for(window.label())?.heard(window.label()),
        Some(true) => window.destroy().map_err(|err| err.to_string())?,
        Some(false) => hub.stay(),
    }
    Ok(())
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
    let win = child_window(
        &app,
        &heli_label,
        "Helicorder",
        &init_payload,
        (1120.0, 680.0),
        (600.0, 380.0),
    )
    .inspect_err(|_| hub.window_closed(&heli_label))?;
    forget_when_closed(&win, &hub);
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
    let win = child_window(
        &app,
        &label,
        &format!("{nslc_clean} Analysis"),
        &init_payload,
        (1280.0, 860.0),
        (760.0, 520.0),
    )
    .inspect_err(|_| hub.window_closed(&label))?;
    forget_when_closed(&win, &hub);
    Ok(label)
}

/// Opens the tsunami window, or brings it to the front, with a new tab filled
/// in from the event `prefill` names. Without one the page opens a blank tab,
/// unless it has one.
#[tauri::command]
pub(crate) async fn open_tsunami_window(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    prefill: Option<TsunamiPrefill>,
) -> Result<(), String> {
    let request = match prefill {
        Some(prefill) => {
            let (hub, caller) = (Arc::clone(hub.inner()), window.label().to_string());
            Some(blocking(move || hub.tsunami_request(&caller, prefill)).await??)
        }
        None => None,
    };
    hub.live.engine.tsunami().prepare();
    if !hub.register_tsunami() {
        // A window that another click is still opening gets the tab once its
        // page is there.
        let tab = json!({ "type": "tsunami_tab", "request": request });
        hub.live.hand_off(TSUNAMI_WINDOW, tab);
        if let Some(existing) = app.get_webview_window(TSUNAMI_WINDOW) {
            bring_to_front(&existing);
        }
        return Ok(());
    }
    let win = child_window(
        &app,
        TSUNAMI_WINDOW,
        "Tsunami",
        &json!({ "mode": "tsunami", "request": request }),
        (1280.0, 860.0),
        (960.0, 640.0),
    )
    .inspect_err(|_| hub.window_closed(TSUNAMI_WINDOW))?;
    ask_before_closing(&win, &hub);
    let hub = Arc::clone(hub.inner());
    on_destroyed(&win, move || {
        hub.window_closed(TSUNAMI_WINDOW);
        leave::desk_closed(&app, TSUNAMI_WINDOW);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that no capability names cannot use the core commands.
    #[test]
    fn the_tsunami_window_has_the_default_permissions() {
        let text = include_str!("../../capabilities/default.json");
        let capability: Value = serde_json::from_str(text).expect("json");
        let windows = capability["windows"].as_array().expect("windows");
        assert!(windows.contains(&json!(TSUNAMI_WINDOW)));
    }

    #[test]
    fn a_child_window_gets_its_title_and_params_script() {
        let version = version::label(env!("CARGO_PKG_VERSION"));
        assert_eq!(
            window_title("TW.NACB..BHZ Analysis"),
            format!("QuakeNeko • {version} — TW.NACB..BHZ Analysis")
        );
        assert_eq!(
            params_script(&json!({"mode": "log"})),
            "window.__QN_WINDOW_PARAMS__ = {\"mode\":\"log\"};"
        );
    }
}
