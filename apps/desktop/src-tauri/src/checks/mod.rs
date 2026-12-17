//! Headless check modes. Each one drives the real shell, then exits.

pub(crate) mod eventcheck;
pub(crate) mod realcheck;
pub(crate) mod record;
pub(crate) mod smoke;

use tauri::Manager;

/// Keeps the `main` window ordered in, off-screen, at a real size. `hide`
/// is orderOut: on macOS that webview has no layout size, so the canvas
/// stays 0×0 and WebGL never paints. Returns what failed, for the caller to
/// report or ignore.
fn park_offscreen(app: &tauri::App) -> Vec<String> {
    let mut failed = Vec::new();
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_size(tauri::LogicalSize::new(1280.0, 800.0)) {
            failed.push(format!("failed to size window: {error}"));
        }
        if let Err(error) = window.set_position(tauri::LogicalPosition::new(-16_000.0, -16_000.0)) {
            failed.push(format!("failed to move window: {error}"));
        }
    }
    failed
}

fn coverage_seconds(spans: &[qn_engine::SpanMeta], state: &str) -> f64 {
    spans
        .iter()
        .filter(|span| span.state == state)
        .map(|span| span.t1 - span.t0)
        .sum()
}
