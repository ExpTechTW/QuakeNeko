//! Thin Tauri shell. Commands forward to [`qn_engine`]; the frontend only displays.

#[cfg(feature = "bridge")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use qn_engine::EngineCommand;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WindowEvent};

use crate::checks::eventcheck::arm_eventcheck;
use crate::checks::realcheck::arm_realcheck;
use crate::checks::record::arm_record;
use crate::checks::smoke::arm_smoke_timeout;
use crate::hub::ShellHub;
use crate::modes::{Mode, mode_from_env};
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
    let (gpu_path, gpu_active) = gpu::init_startup(mode == Mode::Normal);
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
        .manage(gpu::GpuState::new(gpu_path, gpu_active))
        .manage(window::BackgroundState::new(mode == Mode::Normal))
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
            let live = Arc::new(
                Shell::start(mode, data_dir.clone(), events_dir.clone())
                    .map_err(std::io::Error::other)?,
            );
            spawn_forwarder(&live);
            if mode == Mode::Normal
                && let Some(cache_dir) = data_dir.clone()
            {
                let live_for_cat = Arc::clone(&live);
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
                    let _ = live_for_cat.send(EngineCommand::ApplyGlobalCatalog);
                });
            }
            let resp_dir = app_data_dir.as_ref().or(data_dir.as_ref());
            if let Some(dir) = resp_dir {
                let db_path = dir.join(qn_engine::RESPONSES_DB_FILENAME);
                // One-time migration if a responses.db was created in the cache dir earlier.
                if !db_path.exists()
                    && let Some(cache_dir) = data_dir.as_ref()
                    && cache_dir != dir
                {
                    let legacy = cache_dir.join(qn_engine::RESPONSES_DB_FILENAME);
                    if legacy.is_file() {
                        let _ = std::fs::create_dir_all(dir);
                        let _ = std::fs::rename(&legacy, &db_path)
                            .or_else(|_| std::fs::copy(&legacy, &db_path).map(|_| ()));
                    }
                }
                if let Err(err) = qn_engine::init_responses_db(&db_path) {
                    log::warn!(
                        "responses: failed to open sqlite store {}: {err}",
                        db_path.display()
                    );
                }
            }
            app.manage(Arc::new(ShellHub::new(
                live,
                data_dir,
                app_data_dir,
                events_dir,
            )));
            app.manage(audio::AudioEngine::new());
            let win_state = window_state::WindowStateStore::new(app.handle(), mode == Mode::Normal);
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
            commands::engine::engine_info,
            commands::logs::frontend_log,
            commands::engine::quit,
            commands::engine::set_viewport,
            commands::engine::set_helicorder,
            commands::engine::event_command,
            commands::engine::remove_viewport,
            commands::engine::connect_sources,
            commands::engine::refresh_source_fdsn,
            commands::engine::search_available_streams,
            commands::engine::list_available_stations,
            commands::engine::subscribe_channels,
            commands::engine::unsubscribe_channels,
            commands::engine::test_source,
            commands::engine::disconnect,
            commands::engine::set_ntp_server,
            commands::engine::subscribe_frames,
            commands::engine::subscribe_events,
            commands::engine::frame_drawn,
            commands::engine::monitor_command,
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
            window::set_background_run,
            gpu::get_hardware_acceleration,
            gpu::set_hardware_acceleration,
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
