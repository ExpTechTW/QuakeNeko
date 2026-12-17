//! `QN_SMOKE=1`: the page must draw the checked-in frame.

use std::sync::atomic::Ordering;
use std::thread;

use super::park_offscreen;
use crate::modes::{SMOKE_DONE, SMOKE_TIMEOUT, smoke_timeout};

pub(crate) fn arm_smoke_timeout(app: &tauri::App) {
    // Success still requires the page to draw into the parked window's canvas.
    for failure in park_offscreen(app) {
        eprintln!("smoke mode: {failure}");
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
