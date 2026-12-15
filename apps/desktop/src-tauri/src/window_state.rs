//! Remembers window position, size, and maximized state across restarts.
//!
//! Kept in the settings store's `window` section (docs/SETTINGS_FORMAT.md
//! 4.13, docs/STATE.md P17), which this module is the only writer of: the
//! same file in dev and bundled builds, never exported by default. Builds
//! before P17 kept it in `<app_config_dir>/window-state.json` (falling back
//! to `<app_cache_dir>/window-state.json`); [`move_legacy_file`] moves that
//! file into the store once. Restores before the main window is shown so
//! there is no startup jump, and validates against currently connected
//! monitors so unplugging an external display never strands the window
//! off-screen.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use qn_engine::ConfigStore;
pub use qn_engine::config::WindowBounds;
use qn_engine::config::WindowSettings;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, WindowEvent};

use crate::legacy_file::{self, Moved};

/// The file builds before P17 kept the geometry in.
const LEGACY_FILE_NAME: &str = "window-state.json";
const MIN_WIDTH: u32 = 320;
const MIN_HEIGHT: u32 = 220;
const MIN_VISIBLE_W: i64 = 80;
const MIN_VISIBLE_H: i64 = 60;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MonitorRect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct Inner {
    /// The geometry last restored or captured, per label: what a capture
    /// compares with.
    known: HashMap<String, WindowBounds>,
    /// Captured since the last save, per label.
    pending: BTreeMap<String, WindowBounds>,
    last_change: Option<Instant>,
    flushing: bool,
}

impl Inner {
    /// Note the geometry of window `label`: `live` is its current bounds
    /// (`None` when they cannot be read or are unusable). A maximized window
    /// keeps the bounds it had before, so un-maximizing after a restart goes
    /// back to them. Returns whether anything changed.
    fn note(&mut self, label: &str, live: Option<WindowBounds>, maximized: bool) -> bool {
        let next = match (maximized, self.known.get(label)) {
            (true, Some(existing)) if existing.maximized => return false,
            (true, Some(existing)) => WindowBounds {
                maximized: true,
                ..existing.clone()
            },
            (_, _) => match live {
                Some(b) if self.known.get(label) != Some(&b) => b,
                _ => return false,
            },
        };
        self.known.insert(label.to_owned(), next.clone());
        self.pending.insert(label.to_owned(), next);
        true
    }
}

pub struct WindowStateStore {
    /// The store the geometry lives in; `None` turns this off (the check
    /// modes never touch the user's settings).
    config: Option<ConfigStore>,
    inner: Arc<Mutex<Inner>>,
}

impl WindowStateStore {
    pub fn new(config: Option<ConfigStore>) -> Self {
        let known = config
            .as_ref()
            .map(|c| stored_windows(c).into_iter().collect())
            .unwrap_or_default();
        Self {
            config,
            inner: Arc::new(Mutex::new(Inner {
                known,
                ..Inner::default()
            })),
        }
    }

    /// Applies any remembered geometry to `window` before it becomes visible.
    /// It is read from the store now, so a change made since this store was
    /// created (another process, an imported backup) is used.
    pub fn restore(&self, window: &WebviewWindow) {
        let Some(config) = &self.config else {
            return;
        };
        let label = window.label();
        let Some(saved) = stored_windows(config).remove(label) else {
            return;
        };
        lock(&self.inner)
            .known
            .insert(label.to_owned(), saved.clone());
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
        if self.config.is_none() {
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
        let Some(config) = &self.config else {
            return;
        };
        let pending = std::mem::take(&mut lock(&self.inner).pending);
        save(config, &pending);
    }

    fn capture(&self, window: &WebviewWindow, immediate: bool) {
        if window.is_minimized().unwrap_or(false) {
            return;
        }
        let maximized = window.is_maximized().unwrap_or(false);
        let live = read_live_bounds(window, maximized);
        self.record(window.label(), live, maximized, immediate);
    }

    /// Note `live` for `label`; save it after the debounce, or leave it for
    /// the [`Self::flush_now`] that follows when `immediate`.
    fn record(&self, label: &str, live: Option<WindowBounds>, maximized: bool, immediate: bool) {
        let changed = lock(&self.inner).note(label, live, maximized);
        if changed && !immediate {
            self.schedule_flush();
        }
    }

    fn schedule_flush(&self) {
        let Some(config) = self.config.clone() else {
            return;
        };
        let spawn = {
            let mut guard = lock(&self.inner);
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
                    let pending = {
                        let mut guard = lock(&inner);
                        if guard.pending.is_empty() {
                            guard.flushing = false;
                            return;
                        }
                        if let Some(last) = guard.last_change
                            && last.elapsed() < SAVE_DEBOUNCE
                        {
                            continue;
                        }
                        std::mem::take(&mut guard.pending)
                    };
                    save(&config, &pending);
                }
            })
            .ok();
    }
}

fn lock(inner: &Mutex<Inner>) -> std::sync::MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(|e| e.into_inner())
}

/// The stored geometry per label; none when the store cannot be read.
fn stored_windows(config: &ConfigStore) -> BTreeMap<String, WindowBounds> {
    match config.window() {
        Ok(WindowSettings { windows }) => windows,
        Err(err) => {
            log::warn!("window_state: cannot read the window geometry: {err}");
            BTreeMap::new()
        }
    }
}

/// Store the captured labels, keeping every other one in the section.
fn save(config: &ConfigStore, pending: &BTreeMap<String, WindowBounds>) {
    if pending.is_empty() {
        return;
    }
    if let Err(err) = config.save_windows(pending) {
        log::warn!("window_state: cannot save the window geometry: {err}");
    }
}

/// Where builds before P17 kept the geometry: `<app_config_dir>`, else
/// `<app_cache_dir>`.
pub fn legacy_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .or_else(|_| app.path().app_cache_dir())
        .ok()
        .map(|dir| dir.join(LEGACY_FILE_NAME))
}

/// The old file's map of label to bounds, as builds before P17 wrote it.
fn parse_legacy(text: &str) -> Result<HashMap<String, WindowBounds>, String> {
    serde_json::from_str(text).map_err(|err| err.to_string())
}

/// Move the old `window-state.json` at `path` into the `window` section once
/// (see [`crate::legacy_file`]). Labels the store already holds keep their
/// geometry; the file fills the others.
pub fn move_legacy_file(config: &ConfigStore, path: &Path) -> Result<Moved, String> {
    legacy_file::move_into_store(config, path, parse_legacy, |config, name, file| {
        let note = format!("{} windows", file.len());
        config.import_file::<WindowSettings>(name, &note, |value| {
            for (label, bounds) in file {
                value.windows.entry(label).or_insert(bounds);
            }
        })
    })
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

    use std::fs;

    use qn_engine::{ConfigStore, Store};

    use crate::legacy_file::tests::{disk_config, temp_dir};

    const FIXTURE: &str = include_str!("../tests/fixtures/legacy/window-state.json");

    fn b(x: i32, y: i32, width: u32, height: u32, maximized: bool) -> WindowBounds {
        WindowBounds {
            x,
            y,
            width,
            height,
            maximized,
        }
    }

    fn memory_config() -> ConfigStore {
        ConfigStore::new(Store::in_memory().expect("store"))
    }

    /// Captured geometry goes to the `window` section and comes back from
    /// it: a new store over the same settings (the next launch) knows it.
    #[test]
    fn round_trips_through_the_store() {
        let config = memory_config();
        let store = WindowStateStore::new(Some(config.clone()));
        store.record("main", Some(b(42, 84, 720, 540, false)), false, true);
        store.flush_now();
        assert_eq!(
            config.window().expect("window").windows["main"],
            b(42, 84, 720, 540, false)
        );

        // Maximizing keeps the bounds from before, marked maximized.
        store.record("main", Some(b(0, 25, 1440, 875, true)), true, true);
        store.flush_now();
        let saved = b(42, 84, 720, 540, true);
        assert_eq!(config.window().expect("window").windows["main"], saved);

        let next = WindowStateStore::new(Some(config.clone()));
        assert_eq!(lock(&next.inner).known.get("main"), Some(&saved));
        assert_eq!(stored_windows(&config).remove("main"), Some(saved.clone()));
        // Nothing changed: nothing is written.
        let revision = config.store().revision().expect("revision");
        next.record("main", Some(b(0, 25, 1440, 875, true)), true, true);
        next.flush_now();
        assert_eq!(config.store().revision().expect("revision"), revision);
    }

    /// The section is read where it is used and written label by label: a
    /// change made after start (another process, an imported backup) is
    /// what a restore finds, and a save of `main` keeps it. Each save is a
    /// `StoreChange` naming `window`, which sends no `config` notice.
    #[test]
    fn follows_changes_made_elsewhere_and_keeps_them() {
        let dir = temp_dir("winstate-external");
        let config = disk_config(&dir);
        let store = WindowStateStore::new(Some(config.clone()));
        let changes = config.subscribe();

        // Another connection to the same file: another process.
        let other = disk_config(&dir);
        let elsewhere = BTreeMap::from([
            ("main".to_owned(), b(100, 100, 900, 700, false)),
            ("helicorder-1".to_owned(), b(5, 5, 640, 480, false)),
        ]);
        assert!(other.save_windows(&elsewhere).expect("save elsewhere"));
        assert_eq!(stored_windows(&config), elsewhere);
        let change = config
            .store()
            .check_external()
            .expect("check")
            .or_else(|| changes.try_recv().ok())
            .expect("external change");
        assert!(change.sections.iter().any(|s| s == "window"));
        assert!(!crate::notice::sends_config(&change));

        store.record("main", Some(b(200, 150, 1000, 760, false)), false, true);
        store.flush_now();
        let stored = stored_windows(&other);
        assert_eq!(stored["main"], b(200, 150, 1000, 760, false));
        assert_eq!(stored["helicorder-1"], elsewhere["helicorder-1"]);
        drop((store, config, other));
        let _ = fs::remove_dir_all(&dir);
    }

    /// The old `window-state.json` moves into the store once: every label
    /// and value is carried over, and the file is renamed only after the
    /// commit.
    #[test]
    fn migrates_the_old_file_once() {
        let dir = temp_dir("winstate-migrate");
        let old = dir.join(LEGACY_FILE_NAME);
        fs::write(&old, FIXTURE).expect("fixture");
        let config = disk_config(&dir);

        let moved = move_legacy_file(&config, &old).expect("move");
        let renamed = dir.join("window-state.json.migrated");
        assert_eq!(
            moved,
            Moved::Migrated {
                renamed: renamed.clone()
            }
        );
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&renamed).expect("renamed"), FIXTURE);
        let windows = config.window().expect("window").windows;
        assert_eq!(
            windows,
            BTreeMap::from([
                ("main".to_owned(), b(0, 66, 2984, 1704, true)),
                ("manual-1".to_owned(), b(-1440, 25, 1280, 800, false)),
            ])
        );
        assert_eq!(
            config
                .store()
                .migrated(LEGACY_FILE_NAME)
                .expect("meta")
                .as_deref(),
            Some("2 windows")
        );
        // Nothing left to move.
        assert_eq!(move_legacy_file(&config, &old), Ok(Moved::NotFound));
        drop(config);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A crash after the commit and before the rename: the next start finds
    /// the file with the marker set and only renames it, keeping what was
    /// saved since.
    #[test]
    fn an_imported_file_left_behind_is_renamed_not_imported_again() {
        let dir = temp_dir("winstate-crash");
        let old = dir.join(LEGACY_FILE_NAME);
        fs::write(&old, FIXTURE).expect("fixture");
        let config = disk_config(&dir);
        config
            .import_file::<WindowSettings>(LEGACY_FILE_NAME, "2 windows", |w| {
                w.windows.insert("main".into(), b(0, 66, 2984, 1704, true));
            })
            .expect("committed import");
        let since = BTreeMap::from([("main".to_owned(), b(10, 10, 800, 600, false))]);
        config.save_windows(&since).expect("saved since");

        let moved = move_legacy_file(&config, &old).expect("move");
        assert_eq!(
            moved,
            Moved::Renamed {
                renamed: dir.join("window-state.json.migrated")
            }
        );
        assert!(!old.exists());
        assert_eq!(config.window().expect("window").windows, since);
        drop(config);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A file that does not parse, or an import the store refuses, leaves the
    /// file untouched and the store without the marker; an in-memory store
    /// never takes the file.
    #[test]
    fn a_failed_or_in_memory_migration_leaves_the_file() {
        let dir = temp_dir("winstate-fail");
        let old = dir.join(LEGACY_FILE_NAME);

        let memory = memory_config();
        fs::write(&old, FIXTURE).expect("fixture");
        assert_eq!(move_legacy_file(&memory, &old), Ok(Moved::InMemory));
        assert_eq!(fs::read_to_string(&old).expect("kept"), FIXTURE);
        assert!(memory.window().expect("window").windows.is_empty());

        let config = disk_config(&dir);
        fs::write(&old, "{ not json").expect("broken");
        assert!(move_legacy_file(&config, &old).is_err());
        assert_eq!(fs::read_to_string(&old).expect("kept"), "{ not json");
        assert_eq!(
            config.store().migrated(LEGACY_FILE_NAME).expect("meta"),
            None
        );

        // A `window` section from a newer build refuses the import.
        fs::write(&old, FIXTURE).expect("fixture");
        config
            .store()
            .write(|tx| tx.put_section("window", 99, &serde_json::json!({ "windows": {} })))
            .expect("newer section");
        assert!(move_legacy_file(&config, &old).is_err());
        assert_eq!(fs::read_to_string(&old).expect("kept"), FIXTURE);
        assert_eq!(
            config.store().migrated(LEGACY_FILE_NAME).expect("meta"),
            None
        );
        assert!(!dir.join("window-state.json.migrated").exists());
        drop(config);
        let _ = fs::remove_dir_all(&dir);
    }
}
