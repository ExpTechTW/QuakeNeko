//! Remembers window position, size, and maximized state across restarts.
//!
//! Saves to `<app_config_dir>/window-state.json` (falling back to
//! `<app_cache_dir>/window-state.json`). Restores before the main window is
//! shown so there is no startup jump, and validates against currently connected
//! monitors so unplugging an external display never strands the window off-screen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, WindowEvent};

const FILE_NAME: &str = "window-state.json";
const MIN_WIDTH: u32 = 320;
const MIN_HEIGHT: u32 = 220;
const MIN_VISIBLE_W: i64 = 80;
const MIN_VISIBLE_H: i64 = 60;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MonitorRect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct Inner {
    bounds: HashMap<String, WindowBounds>,
    dirty: bool,
    last_change: Option<Instant>,
    flushing: bool,
}

pub struct WindowStateStore {
    enabled: bool,
    path: Option<PathBuf>,
    inner: Arc<Mutex<Inner>>,
}

impl WindowStateStore {
    pub fn new(app: &AppHandle, enabled: bool) -> Self {
        let path = enabled.then(|| resolve_path(app)).flatten();
        let bounds = path.as_deref().map(load_from_disk).unwrap_or_default();
        Self {
            enabled,
            path,
            inner: Arc::new(Mutex::new(Inner {
                bounds,
                dirty: false,
                last_change: None,
                flushing: false,
            })),
        }
    }

    /// Applies any remembered geometry to `window` before it becomes visible.
    pub fn restore(&self, window: &WebviewWindow) {
        if !self.enabled {
            return;
        }
        let label = window.label();
        let saved = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.bounds.get(label).cloned()
        };
        let Some(saved) = saved else {
            return;
        };
        let monitors = collect_monitors(window);
        let Some(resolved) = sanitize_bounds(&saved, &monitors) else {
            return;
        };
        let _ = window.set_size(PhysicalSize::new(resolved.width, resolved.height));
        if let Some((x, y)) = resolved.position {
            let _ = window.set_position(PhysicalPosition::new(x, y));
        } else {
            let _ = window.center();
        }
        if resolved.maximized {
            let _ = window.maximize();
        }
        log::debug!(
            "window_state: restored '{}' ({}x{} at {:?}, maximized={})",
            label,
            resolved.width,
            resolved.height,
            resolved.position,
            resolved.maximized
        );
    }

    /// Records a Tauri window event (`Moved`, `Resized`, `CloseRequested`, `Destroyed`).
    pub fn on_event(&self, window: &WebviewWindow, event: &WindowEvent) {
        if !self.enabled {
            return;
        }
        let label = window.label();
        if label != "main" {
            return;
        }
        match event {
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                self.capture(window, false);
            }
            WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => {
                self.capture(window, true);
                self.flush_now();
            }
            _ => {}
        }
    }

    /// Writes any pending window state immediately (called on exit).
    pub fn flush_now(&self) {
        if !self.enabled {
            return;
        }
        let Some(path) = self.path.as_ref() else {
            return;
        };
        let snapshot = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.dirty {
                return;
            }
            guard.dirty = false;
            guard.bounds.clone()
        };
        save_to_disk(path, &snapshot);
    }

    fn capture(&self, window: &WebviewWindow, immediate: bool) {
        if window.is_minimized().unwrap_or(false) {
            return;
        }
        let maximized = window.is_maximized().unwrap_or(false);
        let label = window.label().to_string();

        let changed = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if maximized {
                if let Some(existing) = guard.bounds.get_mut(&label) {
                    if !existing.maximized {
                        existing.maximized = true;
                        true
                    } else {
                        false
                    }
                } else if let Some(b) = read_live_bounds(window, true) {
                    guard.bounds.insert(label, b);
                    true
                } else {
                    false
                }
            } else if let Some(b) = read_live_bounds(window, false) {
                if guard.bounds.get(&label) != Some(&b) {
                    guard.bounds.insert(label, b);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };

        if changed {
            if immediate {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.dirty = true;
                return;
            }
            self.schedule_flush();
        }
    }

    fn schedule_flush(&self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let spawn = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.dirty = true;
            guard.last_change = Some(Instant::now());
            if guard.flushing {
                false
            } else {
                guard.flushing = true;
                true
            }
        };
        if !spawn {
            return;
        }
        let inner = Arc::clone(&self.inner);
        std::thread::Builder::new()
            .name("qn-winstate".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(SAVE_DEBOUNCE);
                    let snapshot = {
                        let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                        if !guard.dirty {
                            guard.flushing = false;
                            return;
                        }
                        if let Some(last) = guard.last_change
                            && last.elapsed() < SAVE_DEBOUNCE
                        {
                            continue;
                        }
                        guard.dirty = false;
                        guard.bounds.clone()
                    };
                    save_to_disk(&path, &snapshot);
                }
            })
            .ok();
    }
}

fn read_live_bounds(window: &WebviewWindow, maximized: bool) -> Option<WindowBounds> {
    let pos = window.outer_position().ok()?;
    let size = window.inner_size().ok()?;
    if size.width < MIN_WIDTH || size.height < MIN_HEIGHT {
        return None;
    }
    // Windows reports (-32000, -32000) when minimized.
    if pos.x <= -30_000 || pos.y <= -30_000 {
        return None;
    }
    Some(WindowBounds {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
        maximized,
    })
}

fn collect_monitors(window: &WebviewWindow) -> Vec<MonitorRect> {
    let Ok(monitors) = window.available_monitors() else {
        return Vec::new();
    };
    monitors
        .into_iter()
        .map(|m| {
            let pos = m.position();
            let size = m.size();
            MonitorRect {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
            }
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedBounds {
    position: Option<(i32, i32)>,
    width: u32,
    height: u32,
    maximized: bool,
}

fn sanitize_bounds(saved: &WindowBounds, monitors: &[MonitorRect]) -> Option<ResolvedBounds> {
    if saved.width < MIN_WIDTH || saved.height < MIN_HEIGHT {
        return None;
    }
    if monitors.is_empty() {
        return Some(ResolvedBounds {
            position: Some((saved.x, saved.y)),
            width: saved.width,
            height: saved.height,
            maximized: saved.maximized,
        });
    }
    let visible = monitors.iter().any(|m| overlaps_enough(saved, *m));
    if visible {
        Some(ResolvedBounds {
            position: Some((saved.x, saved.y)),
            width: saved.width,
            height: saved.height,
            maximized: saved.maximized,
        })
    } else {
        // Off-screen (e.g. external monitor disconnected): clamp size to primary and center.
        let primary = monitors[0];
        let width = saved.width.min(primary.width.max(MIN_WIDTH));
        let height = saved.height.min(primary.height.max(MIN_HEIGHT));
        Some(ResolvedBounds {
            position: None,
            width,
            height,
            maximized: saved.maximized,
        })
    }
}

fn overlaps_enough(win: &WindowBounds, mon: MonitorRect) -> bool {
    let wx0 = i64::from(win.x);
    let wy0 = i64::from(win.y);
    let wx1 = wx0 + i64::from(win.width);
    let wy1 = wy0 + i64::from(win.height);

    let mx0 = i64::from(mon.x);
    let my0 = i64::from(mon.y);
    let mx1 = mx0 + i64::from(mon.width);
    let my1 = my0 + i64::from(mon.height);

    let ox = (wx1.min(mx1) - wx0.max(mx0)).max(0);
    let oy = (wy1.min(my1) - wy0.max(my0)).max(0);
    ox >= MIN_VISIBLE_W && oy >= MIN_VISIBLE_H
}

fn resolve_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .or_else(|_| app.path().app_cache_dir())
        .ok()
        .map(|dir| dir.join(FILE_NAME))
}

fn load_from_disk(path: &Path) -> HashMap<String, WindowBounds> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_to_disk(path: &Path, bounds: &HashMap<String, WindowBounds>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(json) = serde_json::to_string_pretty(bounds) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_saved_position_when_visible_on_a_monitor() {
        let monitors = vec![MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }];
        let saved = WindowBounds {
            x: 120,
            y: 80,
            width: 640,
            height: 480,
            maximized: false,
        };
        assert_eq!(
            sanitize_bounds(&saved, &monitors),
            Some(ResolvedBounds {
                position: Some((120, 80)),
                width: 640,
                height: 480,
                maximized: false,
            })
        );
    }

    #[test]
    fn centers_and_clamps_when_saved_monitor_is_disconnected() {
        let monitors = vec![MonitorRect {
            x: 0,
            y: 0,
            width: 1440,
            height: 900,
        }];
        let saved = WindowBounds {
            x: 2400,
            y: 100,
            width: 1800,
            height: 1100,
            maximized: false,
        };
        assert_eq!(
            sanitize_bounds(&saved, &monitors),
            Some(ResolvedBounds {
                position: None,
                width: 1440,
                height: 900,
                maximized: false,
            })
        );
    }

    #[test]
    fn rejects_tiny_corrupt_sizes() {
        let saved = WindowBounds {
            x: 0,
            y: 0,
            width: 100,
            height: 80,
            maximized: false,
        };
        assert_eq!(sanitize_bounds(&saved, &[]), None);
    }

    #[test]
    fn round_trips_json_on_disk() {
        let dir = std::env::temp_dir().join(format!("qn-winstate-test-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let mut map = HashMap::new();
        map.insert(
            "main".into(),
            WindowBounds {
                x: 42,
                y: 84,
                width: 720,
                height: 540,
                maximized: true,
            },
        );
        save_to_disk(&path, &map);
        let loaded = load_from_disk(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(loaded, map);
    }
}
