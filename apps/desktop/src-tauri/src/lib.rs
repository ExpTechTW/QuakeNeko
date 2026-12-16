//! Thin Tauri shell. Commands forward to [`qn_engine`]; the frontend only displays.

use std::path::Path;
#[cfg(feature = "bridge")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use qn_engine::{ClockSpec, SharedState};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WindowEvent};

use crate::checks::eventcheck::arm_eventcheck;
use crate::checks::realcheck::arm_realcheck;
use crate::checks::record::arm_record;
use crate::checks::smoke::arm_smoke_timeout;
use crate::hub::ShellHub;
use crate::modes::{Mode, bridge_override, mode_from_env};
use crate::notice::spawn_forwarder;
use crate::paths::{events_dir, resolve_log_dir};
use crate::shell::Shell;

mod audio;
mod awake;
#[cfg(feature = "bridge")]
mod bridge;
mod checks;
mod commands;
mod gpu;
mod hub;
mod intents;
mod legacy_cache;
mod legacy_file;
mod logging;
mod modes;
mod nap;
mod notice;
mod paths;
mod shell;
mod shell_ops;
mod updater;
mod version;
mod window;
mod window_state;

/// How long shutdown may take before the process ends anyway.
const EXIT_GRACE: Duration = Duration::from_millis(1500);
/// The exit code the watchdog uses.
pub(crate) static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The one clock of this process: the system clock in smoke mode (no
/// network), else NTP with `time.ntp_server` or the built-in server. A
/// browser run over the bridge may point it elsewhere with `QN_NTP_SERVER`.
pub(crate) fn clock_spec(mode: Mode) -> ClockSpec {
    match mode {
        Mode::Smoke | Mode::Manual => ClockSpec::System,
        Mode::Normal | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
            ClockSpec::ntp(bridge_override("QN_NTP_SERVER"))
        }
    }
}

/// Where the settings store lives (docs/STATE.md 3.3): `quakeneko.db` in
/// the app data directory for the windowed app; `None` (in memory) for the
/// check modes, which never touch the user's files, and when there is no
/// app data directory.
pub(crate) fn store_dir(mode: Mode, app_data_dir: Option<&Path>) -> Option<&Path> {
    match mode {
        Mode::Normal => app_data_dir,
        Mode::Smoke | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck | Mode::Manual => None,
    }
}

/// A shared state over a private in-memory store, for the bridge.
#[cfg_attr(not(any(feature = "bridge", test)), allow(dead_code))]
pub(crate) fn memory_shared(mode: Mode) -> Result<Arc<SharedState>, String> {
    SharedState::in_memory(clock_spec(mode)).map_err(|err| format!("settings store: {err}"))
}

/// Moves the old `responses.db` into the settings store once
/// (docs/STATE.md 3.4, P15): from the app data directory, or from the cache
/// directory of builds before that. Only into a store on disk: an in-memory
/// one (a check mode, or a store that would not open) would lose the epochs
/// when the old file is renamed. A failure leaves the old file in place and
/// is tried again at the next start.
fn move_legacy_responses(
    shared: &SharedState,
    app_data_dir: Option<&Path>,
    cache_dir: Option<&Path>,
) {
    if shared.store.path().is_none() {
        return;
    }
    let Some(legacy) = qn_engine::legacy_responses_path(&shared.responses, app_data_dir, cache_dir)
    else {
        return;
    };
    match qn_engine::migrate_legacy_responses(&shared.responses, &legacy) {
        Ok(_) => {}
        Err(err) => log::warn!("responses: {} stays where it is: {err}", legacy.display()),
    }
}

/// Moves the shell's old settings files into the settings store once
/// (docs/STATE.md 3.4, P17): `window-state.json` into `window`, and
/// `app-prefs.json` into `general.hardware_acceleration`. Each move is
/// crash-safe and only goes into a store on disk (see [`legacy_file`]); a
/// failure leaves the old file in place and is tried again at the next
/// start.
fn move_legacy_shell_files(
    shared: &SharedState,
    window_state: Option<&Path>,
    app_prefs: Option<&Path>,
) {
    if let Some(path) = window_state {
        let moved = window_state::move_legacy_file(&shared.config, path);
        legacy_file::log_outcome("window_state", path, moved);
    }
    if let Some(path) = app_prefs {
        let moved = gpu::move_legacy_prefs(&shared.config, path);
        legacy_file::log_outcome("gpu", path, moved);
    }
}

/// The process's one [`SharedState`], built once in setup. A store that
/// cannot be opened leaves the app running on an in-memory one, with a
/// warning.
pub(crate) fn open_shared_state(
    mode: Mode,
    app_data_dir: Option<&Path>,
) -> Result<Arc<SharedState>, String> {
    open_shared_state_with(mode, app_data_dir, clock_spec(mode))
}

/// [`open_shared_state`] with the clock given.
fn open_shared_state_with(
    mode: Mode,
    app_data_dir: Option<&Path>,
    clock: ClockSpec,
) -> Result<Arc<SharedState>, String> {
    let in_memory =
        |clock| SharedState::in_memory(clock).map_err(|err| format!("settings store: {err}"));
    let Some(dir) = store_dir(mode, app_data_dir) else {
        return in_memory(clock);
    };
    match SharedState::open_store(dir) {
        Ok(store) => {
            let report = store.report();
            if let Some(renamed) = &report.corrupt_renamed {
                log::warn!(
                    "settings: the store was damaged and moved to {}",
                    renamed.display()
                );
            }
            if store.is_read_only() {
                log::warn!("settings: the store comes from a newer QuakeNeko and is read-only");
            }
            Ok(SharedState::new(store, clock))
        }
        Err(err) => {
            log::warn!(
                "settings: cannot open the store in {} ({err}); keeping settings in memory",
                dir.display()
            );
            in_memory(clock)
        }
    }
}

fn shutdown_shell(app: &tauri::AppHandle) {
    log::info!("QuakeNeko shutting down");
    if let Some(store) = app.try_state::<window_state::WindowStateStore>() {
        store.flush_now();
    }
    if let Some(hub) = app.try_state::<Arc<ShellHub>>() {
        hub.shutdown_all();
    }
    logging::flush();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(feature = "bridge")]
    if std::env::var_os("QN_BRIDGE").is_some() {
        if let Some(dir) = std::env::var_os("QN_LOG_DIR") {
            let _ = logging::init(PathBuf::from(dir));
        } else if std::env::var_os("RUST_LOG").is_some() {
            let _ = env_logger::try_init();
        }
        if let Err(err) = bridge::run() {
            eprintln!("bridge: {err}");
            std::process::exit(1);
        }
        return;
    }

    let mode = mode_from_env();
    // Before any webview exists: the store is only peeked here (see `gpu`).
    let startup_gpu = gpu::init_startup(mode == Mode::Normal);
    if mode == Mode::Normal {
        awake::keep_awake();
    }
    let mut builder = tauri::Builder::default();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if mode == Mode::Normal {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            log::info!("single-instance: second launch detected, focusing main window");
            window::focus_main(app);
        }));
    }
    builder
        .manage(updater::UpdaterState::default())
        // Off until the setup has the store: the windowed app then follows
        // `general.run_in_background`; the check modes have no tray.
        .manage(window::BackgroundState::new(false))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            if let Some(dir) = resolve_log_dir(app, mode) {
                if let Err(err) = logging::init(dir.clone()) {
                    eprintln!("logging: failed to open {}: {err}", dir.display());
                    if std::env::var_os("RUST_LOG").is_some() {
                        let _ = env_logger::try_init();
                    }
                } else {
                    logging::attach_app(app.handle().clone());
                    log::info!(
                        "QuakeNeko {} starting (mode={:?}, log_dir={}, os={}/{})",
                        version::label(env!("CARGO_PKG_VERSION")),
                        mode,
                        dir.display(),
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    );
                    awake::log_state();
                    gpu::log_state();
                }
            } else if std::env::var_os("RUST_LOG").is_some() {
                let _ = env_logger::try_init();
            }
            if let Ok(res_dir) = app.path().resource_dir() {
                qn_engine::assets::register_resource_dir(res_dir);
            }
            let data_dir = app.path().app_cache_dir().ok();
            let app_data_dir = app.path().app_data_dir().ok();
            let events_dir = events_dir(app, mode);
            let shared =
                open_shared_state(mode, app_data_dir.as_deref()).map_err(std::io::Error::other)?;
            // Before any engine starts, so every one sees the old epochs.
            move_legacy_responses(&shared, app_data_dir.as_deref(), data_dir.as_deref());
            qn_engine::install_responses(shared.responses.clone());
            // After the responses move, which may still read an old
            // `responses.db` in the cache directory with its sidecars.
            if mode == Mode::Normal
                && let (Some(cache), Some(app_data)) =
                    (data_dir.as_deref(), app_data_dir.as_deref())
            {
                legacy_cache::clean_legacy_cache(cache, app_data);
            }
            // Before anything reads `window` or `general`. The check modes
            // never touch the user's files (their store is in memory too).
            let legacy_window_state = (mode == Mode::Normal)
                .then(|| window_state::legacy_path(app.handle()))
                .flatten();
            move_legacy_shell_files(
                &shared,
                legacy_window_state.as_deref(),
                startup_gpu.legacy.as_deref(),
            );
            if let Some(peeked) = &startup_gpu.store
                && shared.store.path().is_some_and(|opened| opened != peeked)
            {
                log::warn!(
                    "gpu: the launch peeked {} but the settings store is {:?}",
                    peeked.display(),
                    shared.store.path()
                );
            }
            app.manage(gpu::GpuState::new(
                startup_gpu.active,
                shared.config.clone(),
            ));
            if mode == Mode::Normal {
                app.state::<window::BackgroundState>().follow(&shared);
            }
            let live = Arc::new(
                Shell::start(
                    mode,
                    Arc::clone(&shared),
                    data_dir.clone(),
                    events_dir.clone(),
                )
                .map_err(std::io::Error::other)?,
            );
            spawn_forwarder(&live);
            let hub = ShellHub::new(live, data_dir.clone(), events_dir);
            if mode == Mode::Normal
                && let Some(cache_dir) = data_dir.clone()
            {
                // Every engine fills its stations once the catalogue is in,
                // the manual windows' too (docs/STATE.md D19).
                let hub_for_cat = Arc::downgrade(&hub);
                let local_seed = [
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../../data")
                        .join(qn_net::GLOBAL_STATIONS_FILENAME),
                    std::path::PathBuf::from("data").join(qn_net::GLOBAL_STATIONS_FILENAME),
                    std::path::PathBuf::from("../../data").join(qn_net::GLOBAL_STATIONS_FILENAME),
                    std::path::PathBuf::from("../../../data")
                        .join(qn_net::GLOBAL_STATIONS_FILENAME),
                ]
                .into_iter()
                .find(|p| p.is_file());
                qn_net::spawn_global_catalog_loader(cache_dir, local_seed, move |_| {
                    if let Some(hub) = hub_for_cat.upgrade() {
                        hub.global_catalog_ready();
                    }
                });
            }
            app.manage(hub);
            app.manage(audio::AudioEngine::new());
            let win_state = window_state::WindowStateStore::new(
                (mode == Mode::Normal).then(|| shared.config.clone()),
            );
            let app_title = format!("QuakeNeko • {}", version::label(env!("CARGO_PKG_VERSION")));
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.set_title(&app_title);
                win_state.restore(&main_win);
            }
            app.manage(win_state);
            // A window can only start hidden when there is a tray to bring it back.
            let mut tray_ready = false;
            if mode == Mode::Normal {
                let header = MenuItem::with_id(app, "version", &app_title, false, None::<&str>)?;
                let sep = PredefinedMenuItem::separator(app)?;
                let show = MenuItem::with_id(app, "show", "顯示視窗", true, None::<&str>)?;
                let restart = MenuItem::with_id(app, "restart", "重新啟動", true, None::<&str>)?;
                let quit_item = MenuItem::with_id(app, "quit", "結束程式", true, None::<&str>)?;
                let tray_menu =
                    Menu::with_items(app, &[&header, &sep, &show, &restart, &quit_item])?;
                let mut builder = TrayIconBuilder::new()
                    .tooltip(&app_title)
                    .menu(&tray_menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id().as_ref() {
                        "show" => {
                            log::info!("tray: show main window");
                            window::focus_main(app);
                        }
                        "restart" => {
                            log::info!("tray: restart");
                            updater::mark_restart_hidden(app);
                            app.restart();
                        }
                        "quit" => {
                            log::info!("tray: quit");
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                            && let Some(w) = tray.app_handle().get_webview_window("main")
                        {
                            if w.is_visible().unwrap_or(false) {
                                log::info!("tray: hide main window");
                                window::hide_main(tray.app_handle());
                            } else {
                                log::info!("tray: focus main window");
                                window::focus_main(tray.app_handle());
                            }
                        }
                    });
                if let Some(icon) = app.default_window_icon().cloned() {
                    builder = builder.icon(icon);
                }
                match builder.build(app) {
                    Ok(_) => tray_ready = true,
                    Err(err) => log::warn!("tray: failed to build system tray icon: {err}"),
                }
            }
            // A restart taken with the window in the tray (tray menu, or an
            // update) comes back in the tray, through the install at launch too.
            let start_hidden = tray_ready && updater::restart_hidden(app.handle());
            let reveal = move |app: &tauri::AppHandle| {
                updater::clear_restart_hidden(app);
                if start_hidden {
                    log::info!("window: restarted from the tray -> staying hidden");
                    window::hide_main(app);
                } else if let Some(main_win) = app.get_webview_window("main") {
                    let _ = main_win.show();
                    let _ = main_win.set_focus();
                }
            };
            updater::start(app.handle(), mode == Mode::Normal, reveal);
            match mode {
                Mode::Smoke => arm_smoke_timeout(app),
                Mode::Realcheck(seconds) => arm_realcheck(app, seconds),
                Mode::Record => arm_record(app),
                Mode::Eventcheck => arm_eventcheck(app),
                Mode::Normal | Mode::Manual => {}
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            if let Some(store) = app.try_state::<window_state::WindowStateStore>()
                && let Some(win) = app.get_webview_window(window.label())
            {
                store.on_event(&win, event);
            }
            if window.label() == "main"
                && let WindowEvent::CloseRequested { api, .. } = event
                && app
                    .try_state::<window::BackgroundState>()
                    .is_some_and(|bg| bg.is_enabled())
            {
                log::info!("window: main closed -> hiding to tray (background monitoring)");
                api.prevent_close();
                window::hide_main(app);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::backup::backup_command,
            commands::config::config_command,
            commands::engine::engine_info,
            commands::logs::frontend_log,
            commands::engine::quit,
            commands::engine::set_viewport,
            commands::engine::set_helicorder,
            commands::engine::event_command,
            commands::engine::remove_viewport,
            commands::engine::search_available_streams,
            commands::engine::list_available_stations,
            commands::engine::subscribe_channels,
            commands::engine::unsubscribe_channels,
            commands::engine::test_source,
            commands::engine::subscribe_frames,
            commands::engine::subscribe_events,
            commands::engine::frame_drawn,
            commands::monitor::monitor_command,
            commands::engine::play_alert_sound,
            commands::files::open_auto_events_dir,
            commands::files::open_saved_events_dir,
            commands::files::render_report_png,
            commands::files::save_report_png,
            commands::files::save_png_bytes,
            commands::logs::log_dir,
            commands::logs::open_log_dir,
            commands::logs::log_entries,
            commands::logs::log_clear,
            commands::windows::open_log_window,
            commands::windows::open_helicorder_window,
            commands::windows::open_analysis_window,
            commands::responses::analyze_channel,
            commands::responses::inspect_channel,
            commands::responses::get_responses_summary,
            commands::responses::import_response_files,
            commands::responses::pick_and_import_response_files,
            commands::responses::pick_and_import_response_folders,
            commands::responses::query_responses,
            commands::responses::delete_response_epoch,
            commands::responses::clear_responses,
            commands::windows::open_manual_window,
            commands::history::probe_history_region,
            commands::history::search_global_stations,
            commands::history::fetch_history,
            commands::files::pick_mseed_files,
            commands::files::import_mseed_paths,
            window::window_focus,
            window::window_request_attention,
            gpu::get_hardware_acceleration,
            gpu::restart_app,
            updater::update_pending,
            updater::update_check,
            updater::update_restart
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => {
                log::info!("app: Dock reopen -> focusing main window");
                window::focus_main(app);
            }
            RunEvent::Exit => {
                // Leaving must never wait on the network: network threads may sit in a
                // blocking read for a long time, so the process ends regardless.
                thread::spawn(|| {
                    thread::sleep(EXIT_GRACE);
                    std::process::exit(EXIT_CODE.load(Ordering::SeqCst));
                });
                shutdown_shell(app);
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use qn_engine::ConfigCommand;
    use qn_net::FALLBACK_NTP;
    use serde_json::json;

    /// A fresh directory under the temp directory: tests never touch the
    /// user's real app data.
    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!("qn-desktop-{tag}-{}-{nanos}", std::process::id()))
    }

    fn hide_labels() -> ConfigCommand {
        ConfigCommand::Set {
            section: "map".into(),
            patch: json!({ "show_labels": false })
                .as_object()
                .cloned()
                .expect("patch object"),
        }
    }

    #[test]
    fn store_opens_in_app_data_dir_and_check_modes_use_memory() {
        let root = temp_root("store");

        // The windowed app opens <app_data_dir>/quakeneko.db, creating the
        // directory, and finds what it wrote after a restart.
        let app_data = root.join("app data");
        let db = app_data.join(qn_engine::STORE_FILENAME);
        let shared = open_shared_state_with(Mode::Normal, Some(&app_data), ClockSpec::System)
            .expect("windowed store");
        assert_eq!(shared.store.path(), Some(db.as_path()));
        assert!(db.is_file());
        shared.config.apply(hide_labels()).expect("write a setting");
        drop(shared);
        let again = open_shared_state_with(Mode::Normal, Some(&app_data), ClockSpec::System)
            .expect("reopened store");
        assert!(!again.config.view().expect("view").map.show_labels);
        drop(again);

        // The check modes never touch the directory: their store is in memory.
        let untouched = root.join("check modes");
        for mode in [
            Mode::Smoke,
            Mode::Realcheck(30),
            Mode::Record,
            Mode::Eventcheck,
        ] {
            assert_eq!(store_dir(mode, Some(&untouched)), None, "{mode:?}");
            let shared = open_shared_state_with(mode, Some(&untouched), ClockSpec::System)
                .expect("check-mode store");
            assert_eq!(shared.store.path(), None, "{mode:?}");
            assert_eq!(shared.config.view().expect("view").revision, 0);
        }
        let smoke = open_shared_state(Mode::Smoke, Some(&untouched)).expect("smoke store");
        assert_eq!(smoke.store.path(), None);
        assert!(
            !untouched.exists(),
            "a check mode created {}",
            untouched.display()
        );

        // Smoke mode stays off the network; the others run one NTP clock on
        // `time.ntp_server` or the built-in server, with the fallback behind.
        assert!(matches!(clock_spec(Mode::Smoke), ClockSpec::System));
        assert_eq!(smoke.clock_status().server, "");
        for mode in [
            Mode::Normal,
            Mode::Realcheck(30),
            Mode::Record,
            Mode::Eventcheck,
        ] {
            assert!(
                matches!(
                    clock_spec(mode),
                    ClockSpec::Ntp { host: None, ref fallbacks } if fallbacks == &[FALLBACK_NTP]
                ),
                "{mode:?}"
            );
        }

        // No app data directory, or one that cannot be created: the app
        // still starts, on an in-memory store.
        let none = open_shared_state_with(Mode::Normal, None, ClockSpec::System).expect("memory");
        assert_eq!(none.store.path(), None);
        let blocked = root.join("a file");
        std::fs::write(&blocked, b"not a directory").expect("write a file");
        let fallback = open_shared_state_with(Mode::Normal, Some(&blocked), ClockSpec::System)
            .expect("memory");
        assert_eq!(fallback.store.path(), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// P15 (docs/STATE.md 3.4): the old `responses.db` moves into the
    /// windowed app's store once, and never into an in-memory one, which
    /// would lose its epochs when the old file is renamed.
    #[test]
    fn legacy_responses_move_into_the_store_on_disk_only() {
        let root = temp_root("responses");
        let app_data = root.join("app data");
        std::fs::create_dir_all(&app_data).expect("app data dir");
        // An old file with one imported epoch. The store's own table holds
        // every column of the old one, so it stands in for it.
        let old = app_data.join(qn_engine::RESPONSES_DB_FILENAME);
        {
            let file =
                qn_engine::ResponseStore::new(qn_engine::Store::open(&old).expect("old file"));
            let xml = r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XQ"><Station code="QNOLD">
    <Channel code="HHZ" locationCode="00" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>4.2E8</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#;
            let epochs = qn_engine::parse_stationxml_responses(xml, "mine.xml").expect("parse");
            file.insert_epochs(epochs, qn_engine::ResponseOrigin::User)
                .expect("insert");
        }

        let memory = open_shared_state_with(Mode::Normal, None, ClockSpec::System).expect("memory");
        move_legacy_responses(&memory, Some(&app_data), None);
        assert!(old.is_file(), "an in-memory store leaves the old file");
        assert_eq!(memory.responses.summary().epoch_count, 0);

        let shared = open_shared_state_with(Mode::Normal, Some(&app_data), ClockSpec::System)
            .expect("windowed store");
        move_legacy_responses(&shared, Some(&app_data), None);
        assert!(!old.exists());
        assert!(app_data.join("responses.db.migrated").is_file());
        let rows = shared.responses.query("QNOLD", 10).expect("query");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source_file, "mine.xml");
        // Nothing to move the next time.
        move_legacy_responses(&shared, Some(&app_data), None);
        assert_eq!(shared.responses.summary().epoch_count, 1);
        drop(shared);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// P17 (docs/STATE.md 3.4): the old `window-state.json` and
    /// `app-prefs.json` move into the windowed app's store once, and never
    /// into an in-memory one, which would lose them when they are renamed.
    #[test]
    fn legacy_shell_files_move_into_the_store_on_disk_only() {
        let root = temp_root("shell-files");
        let config_dir = root.join("config");
        let app_data = root.join("app data");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        let window_state = config_dir.join("window-state.json");
        let app_prefs = config_dir.join("app-prefs.json");
        std::fs::write(
            &window_state,
            include_str!("../tests/fixtures/legacy/window-state.json"),
        )
        .expect("window-state.json");
        std::fs::write(
            &app_prefs,
            include_str!("../tests/fixtures/legacy/app-prefs.json"),
        )
        .expect("app-prefs.json");

        let memory = open_shared_state_with(Mode::Normal, None, ClockSpec::System).expect("memory");
        move_legacy_shell_files(&memory, Some(&window_state), Some(&app_prefs));
        assert!(window_state.is_file() && app_prefs.is_file());
        assert!(memory.config.window().expect("window").windows.is_empty());

        let shared = open_shared_state_with(Mode::Normal, Some(&app_data), ClockSpec::System)
            .expect("windowed store");
        move_legacy_shell_files(&shared, Some(&window_state), Some(&app_prefs));
        assert!(!window_state.exists() && !app_prefs.exists());
        assert!(config_dir.join("window-state.json.migrated").is_file());
        assert!(config_dir.join("app-prefs.json.migrated").is_file());
        assert_eq!(shared.config.window().expect("window").windows.len(), 2);
        assert!(
            !shared
                .config
                .general()
                .expect("general")
                .hardware_acceleration
        );
        drop(shared);

        // After a restart: the values are in the store, and the next launch
        // peeks the preference from it.
        let again = open_shared_state_with(Mode::Normal, Some(&app_data), ClockSpec::System)
            .expect("reopened store");
        assert_eq!(again.config.window().expect("window").windows.len(), 2);
        let db = app_data.join(qn_engine::STORE_FILENAME);
        drop(again);
        assert!(!gpu::startup_preference(Some(&db), Some(&app_prefs)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
