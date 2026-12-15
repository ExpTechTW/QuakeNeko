//! `QN_REALCHECK=<seconds>`: report on a real session, then exit.

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use qn_engine::decode_frame;
use tauri::Manager;

use super::coverage_seconds;
use crate::hub::ShellHub;
use crate::shell::Shell;
use crate::{EXIT_CODE, lock};

fn print_realcheck(shell: &Shell) -> i32 {
    let received = shell.received.load(Ordering::Relaxed);
    let drawn = shell.drawn.load(Ordering::Relaxed);
    let bytes = lock(&shell.last_frame).clone();
    let mut out = io::stdout().lock();
    if writeln!(out, "realcheck: frames received {received} drawn {drawn}").is_err() {
        return 1;
    }
    if bytes.is_empty() {
        let _ = writeln!(out, "rows 0");
        let _ = out.flush();
        return 1;
    }
    let Ok((meta, _)) = decode_frame(&bytes) else {
        let _ = writeln!(out, "rows 0");
        let _ = out.flush();
        return 1;
    };
    if writeln!(out, "rows {}", meta.rows.len()).is_err() {
        return 1;
    }
    let mut held_rows = 0usize;
    for row in &meta.rows {
        let held = coverage_seconds(&row.coverage, "held");
        let empty = coverage_seconds(&row.coverage, "empty");
        let failed = coverage_seconds(&row.coverage, "failed");
        let awaiting = coverage_seconds(&row.coverage, "awaiting");
        if held > 0.0 {
            held_rows += 1;
        }
        if writeln!(
            out,
            "{} held={held:.1} empty={empty:.1} failed={failed:.1} awaiting={awaiting:.1}",
            row.label
        )
        .is_err()
        {
            return 1;
        }
    }
    let _ = out.flush();
    if held_rows >= 5 { 0 } else { 1 }
}

/// Reports on a real session after `seconds`. The window stays visible: a hidden
/// webview has no layout width, so the page would never set a viewport.
pub(crate) fn arm_realcheck(app: &tauri::App, seconds: u64) {
    let handle = app.handle().clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(seconds));
        let Some(hub) = handle.try_state::<Arc<ShellHub>>() else {
            handle.exit(1);
            return;
        };
        let shell = Arc::clone(&hub.live);
        if shell.stop.load(Ordering::SeqCst) {
            return;
        }
        let code = print_realcheck(&shell);
        EXIT_CODE.store(code, Ordering::SeqCst);
        handle.exit(code);
    });
}
