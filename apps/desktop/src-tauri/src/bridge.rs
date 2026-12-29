//! Blocking WebSocket door onto [`Shell`], compiled with `--features bridge`.
//!
//! One client at a time, on `127.0.0.1`. A text command is
//! `{ "id", "cmd", "args" }` with the argument names `TauriEngine` uses.
//! The reply is `{ "reply", "ok" }` or `{ "reply", "err" }`. Each notice is
//! `{ "notice" }` around the value [`crate::notice::notice_json`] produced, and each
//! frame is a binary message of those exact bytes.

use std::io::{self, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use qn_engine::backup::BackupTokens;
use qn_engine::test_source_connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tungstenite::protocol::WebSocket;
use tungstenite::{Error, Message, accept};

use crate::commands::config::{self, MAIN_WINDOW};
use crate::commands::engine::SOURCE_TEST_TIMEOUT;
use crate::commands::files::png_base64;
use crate::commands::history::{parse_history_targets, probe_region};
use crate::commands::responses::calibration_mode;
use crate::commands::tsunami::Started;
use crate::commands::{logs, monitor};
use crate::modes::Mode;
use crate::notice::{BRIDGE_PAGE, spawn_forwarder, spawn_shared_forwarder};
use crate::shell::Shell;

/// How often a blocked read returns so queued frames can be written.
const POLL: Duration = Duration::from_millis(20);

/// `identifier` in `tauri.conf.json`. Tauri's cache directory is the platform
/// cache directory plus this name.
const CACHE_ID: &str = "tw.exptech.quakeneko.desktop";

pub(crate) fn run() -> Result<(), String> {
    let raw = std::env::var("QN_BRIDGE").map_err(|_| "QN_BRIDGE is not set".to_string())?;
    let raw = raw.trim();
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("QN_BRIDGE must be a TCP port, got {raw}"))?;
    let cache = cache_dir()?;
    // Browser runs never open the user's settings: the store is in memory.
    let shell = Arc::new(Shell::start(
        Mode::Normal,
        crate::memory_shared(Mode::Normal)?,
        Some(cache),
        Some(bridge_events_dir()),
    )?);
    // Its engine looks responses up in that memory store too, and in the
    // temporary one.
    shell.shared.install_responses();
    spawn_forwarder(&shell);
    attach_shared(&shell);
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|err| err.to_string())?;
    let addr = listener.local_addr().map_err(|err| err.to_string())?;
    eprintln!("bridge: listening on {addr}");
    let _ = io::stderr().flush();
    serve(&shell, &listener)
}

/// The bridge's `qn-shared` thread: the settings view and the responses
/// summary go to its one shell, which it holds weakly.
fn attach_shared(shell: &Arc<Shell>) {
    let weak = Arc::downgrade(shell);
    spawn_shared_forwarder(&shell.shared, move || {
        weak.upgrade().map(|shell| vec![shell])
    });
}

/// Browser tests save events here, never into the user's Documents folder:
/// `QN_EVENTS_DIR`, else a folder of this process under the temp directory.
fn bridge_events_dir() -> PathBuf {
    std::env::var_os("QN_EVENTS_DIR").map_or_else(
        || std::env::temp_dir().join(format!("quakeneko-events-{}", std::process::id())),
        PathBuf::from,
    )
}

fn cache_dir() -> Result<PathBuf, String> {
    let path = cache_base()
        .ok_or_else(|| "could not resolve the app cache directory".to_string())?
        .join(CACHE_ID);
    std::fs::create_dir_all(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(path)
}

fn cache_base() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Caches"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|value| !value.is_empty()) {
            return Some(PathBuf::from(xdg));
        }
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache"))
    }
}

fn serve(shell: &Shell, listener: &TcpListener) -> Result<(), String> {
    // The preview token cache, which the hub holds in the windowed app.
    let backups = BackupTokens::new();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Err(err) = handle_client(shell, &backups, stream) {
                    eprintln!("bridge: {err}");
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => return Err(err.to_string()),
        }
    }
}

fn handle_client(shell: &Shell, backups: &BackupTokens, stream: TcpStream) -> Result<(), String> {
    stream.set_nodelay(true).map_err(|err| err.to_string())?;
    let mut socket = accept(stream).map_err(|err| err.to_string())?;
    socket
        .get_mut()
        .set_read_timeout(Some(POLL))
        .map_err(|err| err.to_string())?;
    // The client subscribes as a page of the windowed app does.
    let (tx, rx) = std::sync::mpsc::channel();
    let page = Channel::new(move |body| {
        let _sent = tx.send(message(body));
        Ok(())
    });
    shell.subscribe_frames(BRIDGE_PAGE, page.clone())?;
    shell.subscribe_events(BRIDGE_PAGE, page)?;
    let ended = session(shell, backups, &mut socket, &rx);
    shell.unsubscribe_window(BRIDGE_PAGE);
    ended
}

/// The message for a frame, its bytes, or for a notice, `{ "notice" }`
/// around its JSON text.
fn message(body: InvokeResponseBody) -> Message {
    match body {
        InvokeResponseBody::Raw(frame) => Message::binary(frame),
        InvokeResponseBody::Json(notice) => Message::text(format!("{{\"notice\":{notice}}}")),
    }
}

fn session(
    shell: &Shell,
    backups: &BackupTokens,
    socket: &mut WebSocket<TcpStream>,
    rx: &Receiver<Message>,
) -> Result<(), String> {
    loop {
        while let Ok(message) = rx.try_recv() {
            socket.send(message).map_err(|err| err.to_string())?;
        }
        match socket.read() {
            Ok(Message::Text(text)) => command(shell, backups, socket, text.as_str())?,
            Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
            Ok(Message::Close(_)) => {
                let _ = socket.close(None);
                return Ok(());
            }
            Err(err) if timed_out(&err) => {}
            Err(err) if peer_gone(&err) => return Ok(()),
            Err(err) => return Err(err.to_string()),
        }
    }
}

fn timed_out(err: &Error) -> bool {
    matches!(
        err,
        Error::Io(io)
            if matches!(
                io.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            )
    )
}

fn peer_gone(err: &Error) -> bool {
    match err {
        Error::ConnectionClosed | Error::AlreadyClosed => true,
        Error::Io(io) => matches!(
            io.kind(),
            ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::UnexpectedEof
        ),
        Error::Protocol(protocol) => matches!(
            protocol,
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
        ),
        _ => false,
    }
}

#[derive(Deserialize)]
struct Request {
    id: u64,
    cmd: String,
    #[serde(default)]
    args: Value,
}

fn command(
    shell: &Shell,
    backups: &BackupTokens,
    socket: &mut WebSocket<TcpStream>,
    text: &str,
) -> Result<(), String> {
    let request: Request = match serde_json::from_str(text) {
        Ok(request) => request,
        Err(err) => {
            if let Ok(value) = serde_json::from_str::<Value>(text)
                && let Some(id) = value.get("id").and_then(Value::as_u64)
            {
                return send_text(socket, &reply_err(id, err.to_string()));
            }
            return Err(format!("bad request: {err}"));
        }
    };
    let payload = match dispatch(shell, backups, &request.cmd, &request.args) {
        Ok(value) => reply_ok(request.id, value),
        Err(err) => reply_err(request.id, err),
    };
    send_text(socket, &payload)
}

/// Runs one command and returns its answer, as the windowed app's command of
/// the same name gives it.
fn dispatch(
    shell: &Shell,
    backups: &BackupTokens,
    cmd: &str,
    args: &Value,
) -> Result<Value, String> {
    let shared = &shell.shared;
    match cmd {
        "set_viewport" => answer(shell.set_viewport(argument(args, "spec")?)),
        "set_helicorder" => answer(shell.set_helicorder(argument(args, "spec")?)),
        "remove_viewport" => answer(shell.remove_viewport(argument(args, "id")?)),
        "search_available_streams" => {
            let query = argument(args, "query")?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(60);
            answer(shell.search_available_streams(query, limit as usize))
        }
        "list_available_stations" => answer(shell.list_available_stations()),
        "subscribe_channels" => answer(shell.subscribe_channels(argument(args, "nslcs")?)),
        "unsubscribe_channels" => answer(shell.unsubscribe_channels(argument(args, "nslcs")?)),
        "test_source" => {
            let source = argument(args, "source")?;
            answer(Ok(test_source_connection(&source, SOURCE_TEST_TIMEOUT)))
        }
        "event_command" => answer(shell.event_command(argument(args, "cmd")?)),
        // The bridge serves the browser harness, so replays are allowed here.
        "monitor_command" => answer(monitor::run(shell, argument(args, "cmd")?, true)),
        "open_auto_events_dir" => answer(shell.open_auto_events_dir()),
        "open_saved_events_dir" => answer(shell.open_saved_events_dir()),
        "render_report_png" => {
            let theme = args.get("theme").and_then(Value::as_str).unwrap_or("dark");
            let tz_offset_secs = args.get("tzOffsetSecs").and_then(Value::as_i64);
            let png = shell.render_report_png(theme, tz_offset_secs.unwrap_or(0) as i32)?;
            answer(Ok(png_base64(&png)))
        }
        "render_intensity_png" => {
            let theme = optional(args, "theme")?.unwrap_or_else(|| "dark".to_string());
            let tz_offset_secs = optional(args, "tzOffsetSecs")?.unwrap_or(0);
            let scale = argument(args, "scale")?;
            let t0 = argument(args, "t0")?;
            let t1 = argument(args, "t1")?;
            let png = shell.render_intensity_png(&theme, tz_offset_secs, scale, t0, t1)?;
            answer(Ok(png_base64(&png)))
        }
        "tsunami_catalog" => answer(Ok(shell.engine.tsunami().catalog())),
        "tsunami_resolve" => {
            let request = argument(args, "request")?;
            answer(Ok(shell.engine.tsunami().resolve(&request)))
        }
        "tsunami_start" => {
            let id = shell.engine.tsunami().start(argument(args, "request")?)?;
            answer(Ok(Started { id }))
        }
        "tsunami_request" => answer(Ok(shell.engine.tsunami().request(argument(args, "id")?))),
        "tsunami_cancel" => {
            shell.engine.tsunami().cancel(argument(args, "id")?);
            Ok(Value::Null)
        }
        "tsunami_close" => {
            shell.engine.tsunami().close(argument(args, "id")?);
            Ok(Value::Null)
        }
        "tsunami_outcome" => answer(shell.engine.tsunami().outcome(argument(args, "id")?)),
        // A reply is text, so the bytes go as base64.
        "tsunami_field" => {
            let bytes = shell.engine.tsunami().field(
                argument(args, "id")?,
                argument(args, "field")?,
                argument(args, "grid")?,
                optional(args, "frame")?,
            )?;
            answer(Ok(png_base64(&bytes)))
        }
        "render_tsunami_png" => {
            let theme = optional(args, "theme")?.unwrap_or_else(|| "dark".to_string());
            let tz_offset_secs = optional(args, "tzOffsetSecs")?.unwrap_or(0);
            let png = shell.render_tsunami_png(argument(args, "id")?, &theme, tz_offset_secs)?;
            answer(Ok(png_base64(&png)))
        }
        "save_report_png" | "save_intensity_png" | "save_png_bytes" | "save_tsunami_png" => {
            Err("PNG save dialog is only available in the desktop app".into())
        }
        "log_dir" => answer(Ok(logs::log_dir())),
        "open_log_dir" => answer(logs::open_log_dir()),
        "open_log_window"
        | "open_helicorder_window"
        | "open_analysis_window"
        | "open_manual_window"
        | "open_tsunami_window"
        | "pick_mseed_files" => Err(format!("{cmd} is only available in the desktop app")),
        "analyze_channel" => {
            let nslc = argument(args, "nslc")?;
            let t0 = optional(args, "t0")?;
            let t1 = optional(args, "t1")?;
            let mode = calibration_mode(optional::<String>(args, "calibration")?.as_deref());
            answer(shell.analyze_channel(nslc, t0, t1, mode))
        }
        "intensity_map" => {
            answer(shell.intensity_map(argument(args, "t0")?, argument(args, "t1")?))
        }
        "get_responses_summary" | "import_response_files" => answer(Ok(shared.responses_summary())),
        "classify_dropped_paths" => {
            let paths: Vec<PathBuf> = argument(args, "paths")?;
            answer(Ok(qn_engine::classify_dropped_paths(&paths)))
        }
        "import_temporary_response_files" => {
            let paths: Vec<PathBuf> = argument(args, "paths")?;
            shared.temporary_responses.import_paths(&paths)?;
            answer(Ok(shared.responses_summary()))
        }
        "query_responses" | "query_temporary_responses" => {
            let filter: String = optional(args, "filter")?.unwrap_or_default();
            let limit = optional(args, "limit")?.unwrap_or(100);
            let store = if cmd == "query_responses" {
                &shared.responses
            } else {
                &shared.temporary_responses
            };
            answer(store.query(&filter, limit))
        }
        "delete_response_epoch"
        | "delete_temporary_response_epoch"
        | "save_temporary_response_epoch" => {
            let net: String = argument(args, "net")?;
            let sta: String = argument(args, "sta")?;
            let loc: String = argument(args, "loc")?;
            let cha: String = argument(args, "cha")?;
            let start_ms: i64 = argument(args, "startMs")?;
            let (saved, temporary) = (&shared.responses, &shared.temporary_responses);
            match cmd {
                "delete_response_epoch" => {
                    saved.delete_epoch(&net, &sta, &loc, &cha, start_ms)?;
                }
                "delete_temporary_response_epoch" => {
                    temporary.delete_epoch(&net, &sta, &loc, &cha, start_ms)?;
                }
                _ => {
                    temporary.promote_epoch_into(saved, &net, &sta, &loc, &cha, start_ms)?;
                }
            }
            answer(Ok(shared.responses_summary()))
        }
        "clear_responses" => {
            shared.responses.clear()?;
            answer(Ok(shared.responses_summary()))
        }
        "clear_temporary_responses" => {
            shared.temporary_responses.clear()?;
            answer(Ok(shared.responses_summary()))
        }
        "save_temporary_responses" => {
            shared
                .temporary_responses
                .promote_all_into(&shared.responses)?;
            answer(Ok(shared.responses_summary()))
        }
        "probe_history_region" => {
            let source_ids: Vec<String> = argument(args, "sourceIds")?;
            answer(probe_region(
                shared,
                &source_ids,
                argument(args, "minLat")?,
                argument(args, "maxLat")?,
                argument(args, "minLon")?,
                argument(args, "maxLon")?,
                argument(args, "t0")?,
                argument(args, "t1")?,
            ))
        }
        "search_global_stations" => {
            let query: String = argument(args, "query")?;
            let limit = optional(args, "limit")?.unwrap_or(60).clamp(1, 200);
            answer(Ok(qn_net::search_global_stations(&query, limit)))
        }
        "fetch_history" => {
            let t0 = argument(args, "t0")?;
            let t1 = argument(args, "t1")?;
            let targets = parse_history_targets(argument(args, "targets")?)?;
            answer(shell.fetch_history(t0, t1, targets))
        }
        "import_mseed_paths" => {
            let paths = argument(args, "paths")?;
            let append = args.get("append").and_then(Value::as_bool).unwrap_or(false);
            answer(shell.import_mseed_paths(paths, append))
        }
        "frame_drawn" => {
            shell.frame_drawn(None);
            Ok(Value::Null)
        }
        "engine_info" => answer(Ok(shell.engine_info())),
        // One client, which stands for the main window.
        "config_command" => answer(config::run(shell, MAIN_WINDOW, argument(args, "cmd")?)),
        // No dialogs here: `path` is required.
        "backup_command" => answer(
            qn_engine::backup::run(shared, backups, argument(args, "cmd")?)
                .map_err(|err| err.to_string()),
        ),
        "inspect_channel" => {
            let nslc = argument(args, "nslc")?;
            let t0 = optional(args, "t0")?;
            let t1 = optional(args, "t1")?;
            answer(shell.inspect_channel(nslc, t0, t1))
        }
        // The windowed app plays a sound, opens a dialog or exits. This
        // process does nothing and keeps serving until it is killed.
        "play_alert_sound"
        | "pick_and_import_response_files"
        | "pick_and_import_response_folders"
        | "answer_close"
        | "quit" => Ok(Value::Null),
        other => Err(format!("unknown command {other}")),
    }
}

/// A command's result as its reply carries it; `()` is null.
fn answer(result: Result<impl Serialize, String>) -> Result<Value, String> {
    serde_json::to_value(result?).map_err(|err| err.to_string())
}

fn argument<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    let Some(value) = args.get(name) else {
        return Err(format!("missing {name}"));
    };
    serde_json::from_value(value.clone()).map_err(|err| err.to_string())
}

fn optional<T: DeserializeOwned>(args: &Value, name: &str) -> Result<Option<T>, String> {
    let Some(value) = args.get(name) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|err| err.to_string())
}

fn reply_ok(id: u64, value: Value) -> String {
    serde_json::to_string(&json!({ "reply": id, "ok": value })).expect("reply json")
}

fn reply_err(id: u64, err: String) -> String {
    serde_json::to_string(&json!({ "reply": id, "err": err })).expect("reply json")
}

fn send_text(socket: &mut WebSocket<TcpStream>, text: &str) -> Result<(), String> {
    socket
        .send(Message::text(text))
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::thread;
    use std::time::Instant;

    use crate::notice::tests::smoke_shared;
    use crate::test_support::temp_dir;

    /// A client of a bridge on `shell`, whose server thread waits for the
    /// next client until the test process ends.
    fn client_of(shell: &Arc<Shell>) -> WebSocket<TcpStream> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let addr = listener.local_addr().expect("address");
        let shell = Arc::clone(shell);
        thread::spawn(move || serve(&shell, &listener));
        let stream = TcpStream::connect(addr).expect("connect");
        let (mut socket, _) =
            tungstenite::client(format!("ws://{addr}/"), stream).expect("handshake");
        socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("read timeout");
        socket
    }

    fn read_message(socket: &mut WebSocket<TcpStream>) -> Message {
        let started = Instant::now();
        loop {
            match socket.read() {
                Ok(Message::Ping(_) | Message::Pong(_)) => {}
                Ok(message) => return message,
                Err(Error::Io(err))
                    if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                        && started.elapsed() < Duration::from_secs(2) => {}
                Err(err) => panic!("read: {err}"),
            }
        }
    }

    fn text_of(message: Message) -> String {
        match message {
            Message::Text(text) => text.to_string(),
            other => panic!("expected text, got {other}"),
        }
    }

    #[test]
    fn monitor_commands_reach_the_engine_and_replays_are_allowed() {
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let backups = BackupTokens::new();
        let cmd = |value: Value| {
            dispatch(
                &shell,
                &backups,
                "monitor_command",
                &json!({ "cmd": value }),
            )
        };
        assert_eq!(cmd(json!({"type": "monitor_start"})), Ok(Value::Null));
        assert_eq!(cmd(json!({"type": "monitor_stop"})), Ok(Value::Null));
        assert_eq!(
            cmd(json!({"type": "monitor_replay", "t0": 100.0, "t1": 760.0, "speed": 20})),
            Ok(Value::Null)
        );
        assert!(cmd(json!({"type": "monitor_replay", "t0": 1.0, "t1": 0.0, "speed": 20})).is_err());
        assert!(dispatch(&shell, &backups, "monitor_command", &json!({})).is_err());

        // Settings are stored before the engine gets them; a refused one is not.
        let configure = |step: f64| {
            json!({
                "type": "monitor_configure", "step_s": step, "window_s": 300,
                "notify_magnitude": 2.5, "sound": true, "popup": false,
                "autostart": false, "exclude": ["tw.nacb"],
            })
        };
        assert_eq!(cmd(configure(10.0)), Ok(Value::Null));
        let stored = shell.shared.config.view().expect("view").monitor;
        assert_eq!((stored.step_s, stored.popup), (10.0, false));
        assert_eq!(stored.exclude, ["TW.NACB"]);
        assert!(cmd(configure(0.0)).is_err());
        assert_eq!(shell.shared.config.view().expect("view").monitor, stored);
        shell.shutdown();
    }

    /// The bridge trims the paths and drops the empty ones, as the app does.
    #[test]
    fn import_mseed_paths_drops_blank_paths_like_the_app() {
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let backups = BackupTokens::new();
        let import = |args: Value| dispatch(&shell, &backups, "import_mseed_paths", &args);
        assert_eq!(import(json!({"paths": ["", "  "]})), Ok(json!(0)));
        assert_eq!(import(json!({"paths": [], "append": true})), Ok(json!(0)));
        let missing = std::env::temp_dir().join("quakeneko-no-such-file.mseed");
        assert_eq!(
            import(json!({"paths": [format!(" {} ", missing.display()), "\t"]})),
            Ok(json!(1))
        );
        assert!(import(json!({})).is_err());
        shell.shutdown();
    }

    /// `intensity_map` reaches the engine: an empty store lists no station,
    /// and the engine's refusals come back as the error text.
    #[test]
    fn intensity_map_reaches_the_engine() {
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let backups = BackupTokens::new();
        let call = |args: Value| dispatch(&shell, &backups, "intensity_map", &args);
        let view = call(json!({"t0": 1.7e9, "t1": 1.7e9 + 60.0})).expect("a map");
        assert_eq!(view["stations"], json!([]));
        assert_eq!(
            (view["total"].clone(), view["measured"].clone()),
            (json!(0), json!(0))
        );
        assert_eq!(
            call(json!({"t0": 1.7e9, "t1": 1.7e9 - 1.0})),
            Err(qn_engine::INVALID_WINDOW.to_string())
        );
        assert_eq!(
            call(json!({"t0": 1.7e9, "t1": 1.7e9 + 7200.0})),
            Err(qn_engine::WINDOW_TOO_LONG.to_string())
        );
        assert!(call(json!({"t0": 1.7e9})).is_err());
        shell.shutdown();
    }

    /// `render_intensity_png` reaches the engine with the frontend's
    /// camelCase arguments: an empty store measured nothing, an unknown
    /// scale and a refused window come back as the error text; saving is
    /// the desktop app's alone, as `save_report_png` is.
    #[test]
    fn render_intensity_png_reaches_the_engine() {
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let backups = BackupTokens::new();
        let call = |cmd: &str, args: Value| dispatch(&shell, &backups, cmd, &args);
        let render = |args: Value| call("render_intensity_png", args);
        let nothing = render(json!({
            "theme": "light", "tzOffsetSecs": 28800, "scale": "cwa",
            "t0": 1.7e9, "t1": 1.7e9 + 60.0,
        }));
        assert!(
            nothing
                .as_ref()
                .is_err_and(|err| err.contains("沒有測站測得震度")),
            "{nothing:?}"
        );
        let unknown = render(json!({"scale": "shindo", "t0": 1.7e9, "t1": 1.7e9 + 60.0}));
        assert!(unknown.is_err_and(|err| err.contains("shindo")));
        assert_eq!(
            render(json!({"scale": "jma", "t0": 1.7e9, "t1": 1.7e9 + 7200.0})),
            Err(qn_engine::WINDOW_TOO_LONG.to_string())
        );
        assert_eq!(
            render(json!({"t0": 1.7e9, "t1": 1.7e9 + 60.0})),
            Err("missing scale".to_string())
        );
        assert!(
            call(
                "save_intensity_png",
                json!({"theme": "dark", "tzOffsetSecs": 0, "scale": "cwa",
                       "t0": 1.7e9, "t1": 1.7e9 + 60.0, "defaultName": "x.png"})
            )
            .is_err_and(|err| err.contains("only available in the desktop app"))
        );
        shell.shutdown();
    }

    /// A simulation from the form to its fields over the bridge, with the
    /// frontend's argument names.
    #[test]
    fn tsunami_commands_reach_the_engine() {
        use base64::Engine as _;
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let backups = BackupTokens::new();
        let call = |cmd: &str, args: Value| dispatch(&shell, &backups, cmd, &args);
        let given = |value: Value| json!({"value": value, "from": "user"});
        let request = json!({
            "source": {"name": given(json!("test")), "lat": given(json!(38.0)), "lon": given(json!(144.5)),
                       "mw": given(json!(7.5))},
            "run": {"detail": given(json!("fast")), "hours": given(json!(0.1)),
                    "area": given(json!({"west": 143.0, "east": 146.0,
                                         "south": 36.5, "north": 39.5}))},
        });

        let catalog = call("tsunami_catalog", json!({})).expect("a catalogue");
        assert_eq!(catalog["models"].as_array().map(Vec::len), Some(8));
        let known = call("tsunami_resolve", json!({"request": &request})).expect("an answer");
        assert_eq!(known["setup"]["mw"], json!(7.5));
        assert_eq!(known["error"], Value::Null);
        let blank = call("tsunami_resolve", json!({"request": {}})).expect("an answer");
        assert_eq!(blank["error"]["key"], json!("missing"));
        assert_eq!(blank["setup"], Value::Null);
        assert!(call("tsunami_start", json!({"request": {}})).is_err());
        assert!(call("tsunami_start", json!({})).is_err());

        let id = call("tsunami_start", json!({"request": request})).expect("started")["id"].clone();
        assert_eq!(id, json!(1));
        let kept = call("tsunami_request", json!({"id": id})).expect("the request");
        assert_eq!(kept["source"]["name"], given(json!("test")));
        assert_eq!(kept["run"]["hours"], given(json!(0.1)));
        let started = Instant::now();
        let outcome = loop {
            match call("tsunami_outcome", json!({"id": id})) {
                Ok(outcome) => break outcome,
                Err(err) => assert_eq!(err, qn_engine::NOT_READY),
            }
            assert!(started.elapsed() < Duration::from_secs(60), "too slow");
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(outcome["setup"]["name"], json!("test"));

        let field = |args: Value| call("tsunami_field", args);
        let text = field(json!({"id": id, "field": "surface", "grid": 0, "frame": 0}));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(text.expect("a field").as_str().expect("text"))
            .expect("base64");
        let head = |k: usize| f64::from_le_bytes(bytes[k * 8..][..8].try_into().unwrap());
        assert_eq!(bytes.len(), 64 + 4 * (head(4) * head(5)) as usize);
        // A moment is thinned: its edge may lie a cell of its own further out.
        let area = |side: &str| outcome["grids"][0][side].as_f64().expect("an edge");
        assert!((head(0) - area("west")).abs() < 0.3 && (head(3) - area("north")).abs() < 0.3);
        assert!(field(json!({"id": id, "field": "max_eta", "grid": 0})).is_ok());
        assert!(field(json!({"id": id, "field": "height", "grid": 0})).is_err());

        assert!(call("render_tsunami_png", json!({"id": 9, "theme": "dark"})).is_err());
        for cmd in ["save_tsunami_png", "open_tsunami_window"] {
            let refused = call(cmd, json!({}));
            assert!(refused.is_err_and(|err| err.contains("only available in the desktop app")));
        }
        assert_eq!(call("tsunami_cancel", json!({"id": id})), Ok(Value::Null));
        assert_eq!(call("tsunami_close", json!({"id": id})), Ok(Value::Null));
        assert_eq!(call("tsunami_request", json!({"id": id})), Ok(Value::Null));
        assert_eq!(
            call("tsunami_outcome", json!({"id": id})),
            Err(qn_engine::UNKNOWN_RUN.to_string())
        );
        shell.shutdown();
    }

    /// The temporary response commands reach the shared temporary store as
    /// the app's do: classify a drop, import for now, query, save one,
    /// delete one, save all and clear, each answering both stores' summary.
    #[test]
    fn temporary_response_commands_reach_the_temporary_store() {
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let backups = BackupTokens::new();
        let call = |cmd: &str, args: Value| dispatch(&shell, &backups, cmd, &args);
        let dir = temp_dir("bridge-responses");
        let xml = |sta: &str| {
            format!(
                r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XQ"><Station code="{sta}">
    <Channel code="HHZ" locationCode="" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>4.2E8</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
            )
        };
        let mut paths = Vec::new();
        for sta in ["QBA", "QBB", "QBC"] {
            let path = dir.join(format!("{sta}.xml"));
            std::fs::write(&path, xml(sta)).expect("write");
            paths.push(path.display().to_string());
        }
        let wave = dir.join("wave.mseed");
        std::fs::write(&wave, b"000001D QBA  00HHZXQ\x00\x01").expect("write");

        let split = call(
            "classify_dropped_paths",
            json!({"paths": [paths[0].clone(), wave.display().to_string()]}),
        )
        .expect("classify");
        assert_eq!(split["responses"], json!([paths[0].clone()]));
        assert_eq!(split["others"], json!([wave.display().to_string()]));

        let summary =
            call("import_temporary_response_files", json!({"paths": paths})).expect("import");
        assert_eq!(summary["temporary_epoch_count"], json!(3));
        assert_eq!(summary["epoch_count"], json!(0));
        assert_eq!(summary["temporary_last_import"]["added"], json!(3));
        let rows = call("query_temporary_responses", json!({"filter": "QBA"})).expect("query");
        assert_eq!(rows[0]["temporary"], json!(true));
        let key = |sta: &str, start_ms: &Value| json!({"net": "XQ", "sta": sta, "loc": "", "cha": "HHZ", "startMs": start_ms});
        let start_ms = rows[0]["start_ms"].clone();
        let summary =
            call("save_temporary_response_epoch", key("QBA", &start_ms)).expect("save one");
        assert_eq!(summary["epoch_count"], json!(1));
        assert_eq!(summary["temporary_epoch_count"], json!(2));
        let saved = call("query_responses", json!({})).expect("query");
        assert_eq!(saved[0]["sta"], json!("QBA"));
        assert_eq!(saved[0]["temporary"], json!(false));
        let summary =
            call("delete_temporary_response_epoch", key("QBB", &start_ms)).expect("delete");
        assert_eq!(summary["temporary_epoch_count"], json!(1));
        let summary = call("save_temporary_responses", json!({})).expect("save all");
        assert_eq!(summary["epoch_count"], json!(2));
        assert_eq!(summary["temporary_epoch_count"], json!(0));
        call(
            "import_temporary_response_files",
            json!({"paths": [paths[1].clone()]}),
        )
        .expect("import");
        let summary = call("clear_temporary_responses", json!({})).expect("clear");
        assert_eq!(summary["temporary_epoch_count"], json!(0));
        assert_eq!(summary["epoch_count"], json!(2), "the saved epochs stay");
        assert_eq!(
            call("get_responses_summary", json!({})).expect("summary"),
            summary
        );
        assert!(call("save_temporary_response_epoch", json!({})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        shell.shutdown();
    }

    /// A notice message is `{ "notice" }` around the notice's own JSON
    /// text, key order included.
    #[test]
    fn a_notice_message_wraps_the_notice_text() {
        let notice = json!({
            "type": "monitor",
            "monitor": {"zeta": 1, "alpha": [1.5, null, "é\"\n"], "mid": {"b": true, "a": {}}},
        });
        let body = tauri::ipc::IpcResponse::body(&notice).expect("body");
        assert_eq!(
            text_of(message(body)),
            serde_json::to_string(&json!({ "notice": notice })).expect("json")
        );
    }

    #[test]
    fn cache_dir_is_the_tauri_cache_directory() {
        let dir = cache_dir().expect("cache dir");
        assert!(dir.ends_with(CACHE_ID), "{}", dir.display());
        assert!(dir.is_dir());
    }

    #[test]
    fn websocket_speaks_the_tauri_command_protocol() {
        let shell =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts"));
        let mut socket = client_of(&shell);
        match read_message(&mut socket) {
            Message::Binary(bytes) => assert_eq!(&bytes[..], crate::modes::SMOKE_FRAME),
            other => panic!("expected the smoke frame, got {other}"),
        }

        socket
            .send(Message::text(r#"{"id":1,"cmd":"engine_info","args":{}}"#))
            .unwrap();
        let value: Value = serde_json::from_str(&text_of(read_message(&mut socket))).unwrap();
        assert_eq!(value["reply"], 1);
        assert_eq!(value["ok"].as_str(), Some(qn_engine::version()));
        assert!(value.get("err").is_none());

        socket
            .send(Message::text(
                r#"{"id":3,"cmd":"set_viewport","args":{"spec":{"id":"main","rows":[{"nslc":{"net":"TW","sta":"NACB","loc":"","cha":"BHZ"},"kind":"wave"}],"window":{"kind":"live","span_s":120.0},"px_width":800.0,"display":{"utc_offset_secs":28800}}}}"#,
            ))
            .unwrap();
        let value: Value = serde_json::from_str(&text_of(read_message(&mut socket))).unwrap();
        assert_eq!(value, json!({"reply": 3, "ok": null}));

        socket
            .send(Message::text(r#"{"id":2,"cmd":"set_viewport","args":{}}"#))
            .unwrap();
        let value: Value = serde_json::from_str(&text_of(read_message(&mut socket))).unwrap();
        assert_eq!(value["reply"], 2);
        let err = value["err"].as_str().expect("err string");
        assert!(err.contains("missing"), "{err}");
        assert!(value.get("ok").is_none());

        let notice = json!({"type": "problem", "message": "station metadata failed"});
        crate::notice::publish_notice(&shell, notice.clone());
        let value: Value = serde_json::from_str(&text_of(read_message(&mut socket))).unwrap();
        assert_eq!(value, json!({"notice": notice}));

        let _ = socket.close(None);
        shell.shutdown();
    }

    /// Reads until `done` accepts a text message, skipping frames and other
    /// messages; returns the accepted one.
    fn read_until(
        socket: &mut WebSocket<TcpStream>,
        mut done: impl FnMut(&Value) -> bool,
    ) -> Value {
        let started = Instant::now();
        loop {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "timed out waiting for a message"
            );
            if let Message::Text(text) = read_message(socket) {
                let value: Value = serde_json::from_str(text.as_str()).expect("json");
                if done(&value) {
                    return value;
                }
            }
        }
    }

    fn is_config_notice(value: &Value, revision: u64) -> bool {
        value["notice"]["type"] == json!("config")
            && value["notice"]["config"]["revision"] == json!(revision)
    }

    #[test]
    fn config_command_round_trips_over_the_websocket() {
        let shell =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts"));
        attach_shared(&shell);
        let mut socket = client_of(&shell);

        // A client that attaches gets the retained settings view.
        let first = read_until(&mut socket, |v| is_config_notice(v, 0));
        assert_eq!(first["notice"]["config"]["map"]["show_labels"], json!(true));

        // `set` replies with the new view and announces it as a notice.
        socket
            .send(Message::text(
                json!({
                    "id": 7,
                    "cmd": "config_command",
                    "args": {"cmd": {"type": "set", "section": "map", "patch": {"show_labels": false}}},
                })
                .to_string(),
            ))
            .unwrap();
        let mut reply = None;
        let mut notice = None;
        while reply.is_none() || notice.is_none() {
            let value = read_until(&mut socket, |v| {
                v["reply"] == json!(7) || is_config_notice(v, 1)
            });
            if value["reply"] == json!(7) {
                reply = Some(value);
            } else {
                notice = Some(value);
            }
        }
        let reply = reply.expect("reply");
        assert!(reply.get("err").is_none(), "{reply}");
        assert_eq!(reply["ok"]["revision"], json!(1));
        assert_eq!(reply["ok"]["map"]["show_labels"], json!(false));
        let notice = notice.expect("notice");
        assert_eq!(notice["notice"]["config"], reply["ok"]);

        // The bridge client is the main window: it may read and write the
        // workspace. Refusals come back as errors.
        socket
            .send(Message::text(
                json!({
                    "id": 8,
                    "cmd": "config_command",
                    "args": {"cmd": {"type": "set", "section": "workspace", "patch": {"live_span_s": 120}, "base_revision": 0}},
                })
                .to_string(),
            ))
            .unwrap();
        let value = read_until(&mut socket, |v| v["reply"] == json!(8));
        assert_eq!(value["ok"]["revision"], json!(2));
        socket
            .send(Message::text(
                r#"{"id":9,"cmd":"config_command","args":{"cmd":{"type":"get","include":["workspace"]}}}"#,
            ))
            .unwrap();
        let value = read_until(&mut socket, |v| v["reply"] == json!(9));
        assert_eq!(value["ok"]["workspace"]["live_span_s"], json!(120));
        socket
            .send(Message::text(
                r#"{"id":10,"cmd":"config_command","args":{"cmd":{"type":"set","section":"sources","patch":{}}}}"#,
            ))
            .unwrap();
        let value = read_until(&mut socket, |v| v["reply"] == json!(10));
        let err = value["err"].as_str().expect("err string");
        assert!(err.contains("source_upsert"), "{err}");
        socket
            .send(Message::text(
                r#"{"id":11,"cmd":"config_command","args":{}}"#,
            ))
            .unwrap();
        let value = read_until(&mut socket, |v| v["reply"] == json!(11));
        assert!(
            value["err"].as_str().is_some_and(|e| e.contains("missing")),
            "{value}"
        );

        let _ = socket.close(None);
        shell.shutdown();
    }

    /// The backup round trip over the WebSocket, as the browser's
    /// `BridgeEngine` runs it: preview the every-section fixture, apply it
    /// (the settings notice follows), export it, and preview the export.
    /// `path` is required: there are no dialogs here.
    #[test]
    fn backup_command_round_trips_over_the_websocket() {
        let shell =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts"));
        attach_shared(&shell);
        let mut socket = client_of(&shell);
        let mut next_id = 100;
        let mut call = |socket: &mut WebSocket<TcpStream>, cmd: Value| -> Value {
            next_id += 1;
            let id = next_id;
            socket
                .send(Message::text(
                    json!({"id": id, "cmd": "backup_command", "args": {"cmd": cmd}}).to_string(),
                ))
                .unwrap();
            read_until(socket, |v| v["reply"] == json!(id))
        };
        let dir = temp_dir("bridge-backup");
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/qn-engine/tests/fixtures/settings/settings-v1-all.json.gz");
        let names: Vec<&str> = qn_engine::config::backup_codecs()
            .iter()
            .map(|c| c.name())
            .collect();

        let inventory = call(&mut socket, json!({"type": "inventory"}));
        assert_eq!(
            inventory["ok"]["sections"].as_array().map(Vec::len),
            Some(names.len()),
            "{inventory}"
        );

        let preview = call(&mut socket, json!({"type": "preview", "path": fixture}));
        let preview = &preview["ok"];
        assert_eq!(preview["type"], json!("preview"), "{preview}");
        let sections = preview["sections"].as_array().expect("sections");
        assert_eq!(sections.len(), names.len());
        assert!(
            sections.iter().all(|s| s["importable"] == json!(true)),
            "{preview}"
        );
        let plan: serde_json::Map<String, Value> = names
            .iter()
            .map(|n| ((*n).to_owned(), json!("overwrite")))
            .collect();
        let applied = call(
            &mut socket,
            json!({"type": "apply", "token": preview["token"], "plan": plan}),
        );
        assert_eq!(applied["ok"]["type"], json!("applied"), "{applied}");
        let revision = shell.shared.config.view().expect("view").revision;
        let notice = read_until(&mut socket, |v| is_config_notice(v, revision));
        assert_eq!(notice["notice"]["config"]["map"]["base"], json!("terrain"));
        assert_eq!(shell.shared.responses.summary().epoch_count, 2);

        let out = dir.join("bridge.json.gz");
        let exported = call(
            &mut socket,
            json!({"type": "export", "sections": names, "path": out,
                   "include_downloaded_responses": true}),
        );
        assert_eq!(exported["ok"]["type"], json!("exported"), "{exported}");
        assert_eq!(exported["ok"]["sections"], json!(names));
        assert!(out.is_file());
        let again = call(&mut socket, json!({"type": "preview", "path": out}));
        assert!(
            again["ok"]["sections"]
                .as_array()
                .expect("sections")
                .iter()
                .all(|s| s["importable"] == json!(true) && s["selected"] == json!(false)),
            "{again}"
        );
        // Discarding is idempotent: a second discard is not an error.
        for _ in 0..2 {
            let discarded = call(
                &mut socket,
                json!({"type": "discard", "token": again["ok"]["token"]}),
            );
            assert_eq!(discarded["ok"], json!({"type": "discarded"}), "{discarded}");
        }

        // No dialogs over the bridge.
        for cmd in [
            json!({"type": "export", "sections": ["map"], "path": null}),
            json!({"type": "preview"}),
        ] {
            let reply = call(&mut socket, cmd);
            let err = reply["err"].as_str().expect("err string");
            assert!(err.contains("path"), "{err}");
        }

        let _ = std::fs::remove_dir_all(&dir);
        let _ = socket.close(None);
        shell.shutdown();
    }
}
