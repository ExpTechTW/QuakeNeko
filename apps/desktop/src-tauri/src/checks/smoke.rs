//! `QN_SMOKE=1`: the page must draw the checked-in frame.

use std::sync::atomic::Ordering;
use std::thread;

use tauri::Manager;

use crate::modes::{SMOKE_DONE, SMOKE_TIMEOUT, smoke_timeout};

pub(crate) fn arm_smoke_timeout(app: &tauri::App) {
    // `hide` is orderOut. On macOS that webview has no layout size, so the
    // canvas stays 0×0 and WebGL never paints. Keep a real window ordered in,
    // off-screen. Success still requires the page to draw into that canvas.
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_size(tauri::LogicalSize::new(1280.0, 800.0)) {
            eprintln!("smoke mode: failed to size window: {error}");
        }
        if let Err(error) = window.set_position(tauri::LogicalPosition::new(-16_000.0, -16_000.0)) {
            eprintln!("smoke mode: failed to move window: {error}");
        }
    }
    let handle = app.handle().clone();
    thread::spawn(move || {
        thread::sleep(SMOKE_TIMEOUT);
        if SMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        smoke_timeout();
        handle.exit(1);
    });
}
