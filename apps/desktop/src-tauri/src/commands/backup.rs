//! `backup_command{cmd}` (docs/STATE.md 3.5, P19): export the settings to a
//! `.json.gz` archive, preview one, and import the chosen sections. The work
//! is [`qn_engine::backup`]'s; the shell adds the native dialogs for
//! `path: null` and runs everything on a blocking task. The preview token
//! cache is the hub's ([`ShellHub::backups`]).
//!
//! `apply` only writes the store. Its change reaches every window as the
//! `config` and `responses` notices (the `qn-shared` thread), so this
//! command notifies nobody.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use qn_engine::SharedState;
use qn_engine::backup::{self, BackupCommand, BackupReply, BackupTokens};

use crate::hub::ShellHub;

/// The file dialogs `path: null` opens. Tests pass their own; nothing else
/// may open a real one.
pub(crate) trait Dialogs {
    /// Where to save an export named `default_name`; `None` when cancelled.
    fn save_archive(&self, default_name: &str) -> Option<PathBuf>;
    /// Which archive to preview; `None` when cancelled.
    fn open_archive(&self) -> Option<PathBuf>;
}

/// The native dialogs (`rfd`), shown on the main thread.
struct NativeDialogs {
    app: tauri::AppHandle,
}

impl NativeDialogs {
    fn show(&self, dialog: impl FnOnce() -> Option<PathBuf> + Send + 'static) -> Option<PathBuf> {
        let (tx, rx) = mpsc::channel();
        if let Err(err) = self.app.run_on_main_thread(move || {
            let _ = tx.send(dialog());
        }) {
            log::warn!("backup: cannot show the file dialog: {err}");
            return None;
        }
        rx.recv().ok().flatten()
    }
}

impl Dialogs for NativeDialogs {
    fn save_archive(&self, default_name: &str) -> Option<PathBuf> {
        let name = default_name.to_owned();
        self.show(move || {
            rfd::FileDialog::new()
                .set_title("Export Settings")
                .add_filter("QuakeNeko Settings", &["gz"])
                .set_file_name(&name)
                .save_file()
        })
    }

    fn open_archive(&self) -> Option<PathBuf> {
        self.show(|| {
            // macOS greys out files when filters are mixed (see
            // `pick_mseed_files`); the archive reader checks the content.
            #[cfg(target_os = "macos")]
            let dialog = rfd::FileDialog::new();
            #[cfg(not(target_os = "macos"))]
            let dialog = rfd::FileDialog::new()
                .add_filter("QuakeNeko Settings", &["gz", "json"])
                .add_filter("All Files", &["*"]);
            dialog.set_title("Import Settings").pick_file()
        })
    }
}

/// Run `cmd` on `shared`'s store with the preview tokens `tokens`. A null
/// path opens `dialogs`; closing the dialog replies `cancelled`.
pub(crate) fn run(
    shared: &SharedState,
    tokens: &BackupTokens,
    cmd: BackupCommand,
    dialogs: &dyn Dialogs,
) -> Result<BackupReply, String> {
    let result = match cmd {
        BackupCommand::Export {
            sections,
            include_downloaded_responses,
            path: None,
        } => {
            let name = backup::default_file_name(shared).map_err(|err| err.to_string())?;
            let Some(path) = dialogs.save_archive(&name) else {
                return Ok(BackupReply::Cancelled);
            };
            backup::export(shared, &sections, include_downloaded_responses, &path)
        }
        BackupCommand::Preview { path: None } => {
            let Some(path) = dialogs.open_archive() else {
                return Ok(BackupReply::Cancelled);
            };
            backup::preview(shared, tokens, &path)
        }
        cmd => backup::run(shared, tokens, cmd),
    };
    result.map_err(|err| err.to_string())
}

#[tauri::command]
pub(crate) async fn backup_command(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    cmd: BackupCommand,
) -> Result<BackupReply, String> {
    let hub = Arc::clone(&hub);
    let caller = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || hub.backup(&caller, cmd, &NativeDialogs { app }))
        .await
        .map_err(|err| err.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Read;
    use std::path::Path;
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use qn_engine::config::backup_codecs;
    use qn_engine::{ConfigCommand, ResponseOrigin, parse_stationxml_responses};
    use serde_json::{Value, json};

    use crate::modes::Mode;
    use crate::notice::tests::{page_channel, smoke_shared};
    use crate::shell::Shell;

    /// Dialogs that must never open: every test passes a path.
    struct NoDialogs;

    impl Dialogs for NoDialogs {
        fn save_archive(&self, default_name: &str) -> Option<PathBuf> {
            panic!("a save dialog opened for {default_name}")
        }

        fn open_archive(&self) -> Option<PathBuf> {
            panic!("an open dialog opened")
        }
    }

    /// Dialogs that answer with fixed picks, as a user would.
    #[derive(Default)]
    struct FakeDialogs {
        save: Option<PathBuf>,
        open: Option<PathBuf>,
        asked: RefCell<Vec<String>>,
    }

    impl Dialogs for FakeDialogs {
        fn save_archive(&self, default_name: &str) -> Option<PathBuf> {
            self.asked.borrow_mut().push(default_name.to_owned());
            self.save.clone()
        }

        fn open_archive(&self) -> Option<PathBuf> {
            self.asked.borrow_mut().push("open".to_owned());
            self.open.clone()
        }
    }

    fn smoke_hub() -> Arc<ShellHub> {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        ShellHub::new(live, None, None)
    }

    /// A fresh directory under the temp directory: never the user's files.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "qn-desktop-backup-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/qn-engine/tests/fixtures/settings/settings-v1-all.json.gz")
    }

    /// The JSON of an archive, gzip or plain.
    fn read_json(path: &Path) -> Value {
        let raw = std::fs::read(path).expect("read archive");
        let mut text = Vec::new();
        if raw.starts_with(&[0x1f, 0x8b]) {
            flate2::read::GzDecoder::new(raw.as_slice())
                .read_to_end(&mut text)
                .expect("gunzip");
        } else {
            text = raw;
        }
        serde_json::from_slice(&text).expect("archive JSON")
    }

    fn write_archive(path: &Path, sections: Value) {
        let archive = json!({
            "format": "quakeneko-settings", "version": 1,
            "app_version": "26.1.0-26w50a", "created": "2026-12-15T02:36:12Z",
            "sections": sections,
        });
        std::fs::write(path, serde_json::to_vec_pretty(&archive).expect("json")).expect("write");
    }

    fn names() -> Vec<&'static str> {
        backup_codecs().iter().map(|c| c.name()).collect()
    }

    fn plan(mode: &str) -> Value {
        names()
            .into_iter()
            .map(|n| (n.to_owned(), json!(mode)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    /// `backup_command{cmd}` from window `caller`, as the page sends it.
    fn backup(hub: &ShellHub, caller: &str, cmd: Value) -> Result<Value, String> {
        let cmd: BackupCommand = serde_json::from_value(cmd).map_err(|e| e.to_string())?;
        hub.backup(caller, cmd, &NoDialogs)
            .map(|reply| serde_json::to_value(reply).expect("reply json"))
    }

    fn preview_token(hub: &ShellHub, path: &Path) -> (String, Value) {
        let reply = backup(hub, "main", json!({"type": "preview", "path": path})).expect("preview");
        assert_eq!(reply["type"], json!("preview"), "{reply}");
        (reply["token"].as_str().expect("token").to_owned(), reply)
    }

    fn section<'a>(preview: &'a Value, name: &str) -> &'a Value {
        preview["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .find(|s| s["section"] == json!(name))
            .unwrap_or_else(|| panic!("no section {name} in {preview}"))
    }

    /// JSON equality with every number compared as `f64` (`30` == `30.0`).
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
            (Value::Array(x), Value::Array(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
            }
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
            }
            _ => a == b,
        }
    }

    /// The settings every window sees plus the workspace and the windows,
    /// without the revisions.
    fn settings(hub: &ShellHub) -> Value {
        let mut view =
            serde_json::to_value(hub.shared.config.view_with(true).expect("view")).expect("json");
        let doc = view.as_object_mut().expect("view object");
        doc.remove("revision");
        doc.remove("section_revisions");
        doc.insert(
            "window".into(),
            serde_json::to_value(hub.shared.config.window().expect("window")).expect("json"),
        );
        view
    }

    fn revision(hub: &ShellHub) -> u64 {
        hub.shared.config.view().expect("view").revision
    }

    fn epochs(hub: &ShellHub) -> Vec<String> {
        let mut rows: Vec<String> = hub
            .shared
            .responses
            .query("", 100)
            .expect("query")
            .into_iter()
            .map(|e| format!("{}.{}.{}.{}", e.net, e.sta, e.loc, e.cha))
            .collect();
        rows.sort();
        rows
    }

    fn station_xml(sta: &str) -> String {
        format!(
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XQ"><Station code="{sta}">
    <Channel code="HHZ" locationCode="00" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>4.2E8</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
        )
    }

    fn insert_epoch(hub: &ShellHub, sta: &str, origin: ResponseOrigin) {
        let parsed = parse_stationxml_responses(&station_xml(sta), "test.xml").expect("xml");
        hub.shared
            .responses
            .insert_epochs(parsed, origin)
            .expect("insert");
    }

    /// The fixture through every step: preview, apply every section, export
    /// every section (the fixture's data comes back), preview the export
    /// (nothing would change), and apply it again (the store is unchanged
    /// but its revision, format 7.4).
    #[test]
    fn backup_export_preview_apply_round_trip() {
        let hub = smoke_hub();
        let dir = temp_dir("round-trip");
        let names = names();

        let inventory = backup(&hub, "main", json!({"type": "inventory"})).expect("inventory");
        let listed: Vec<&str> = inventory["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .map(|s| s["section"].as_str().expect("name"))
            .collect();
        assert_eq!(listed, names);
        // Summaries are data the page words in its locale, never sentences.
        for s in inventory["sections"].as_array().expect("sections") {
            assert!(s["summary"]["kind"].is_string(), "{s}");
        }
        assert_eq!(
            inventory["sections"][1]["summary"],
            json!({"kind": "ntp_built_in"})
        );

        let (token, preview) = preview_token(&hub, &fixture());
        assert_eq!(
            preview["file"],
            json!({"name": "settings-v1-all.json.gz", "version": 1,
                   "app_version": "26.1.0-26w50a", "created": "2026-12-15T02:36:12Z"})
        );
        assert_eq!(preview["problems"], json!([]));
        let mut previewed: Vec<&str> = preview["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .map(|s| s["section"].as_str().expect("name"))
            .collect();
        previewed.sort_unstable();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(previewed, sorted, "every section, responses included");
        for name in &names {
            let s = section(&preview, name);
            assert_eq!(s["known"], json!(true), "{s}");
            assert_eq!(s["importable"], json!(true), "{s}");
            assert_eq!(s["selected"], json!(true), "{s}");
        }
        assert_eq!(section(&preview, "responses")["diff"]["added"], json!(2));
        assert_eq!(
            section(&preview, "time")["summary"],
            json!({"kind": "ntp_server", "host": "time.google.com"})
        );
        assert_eq!(section(&preview, "sources")["diff"]["added"], json!(2));
        assert_eq!(
            section(&preview, "map")["diff"],
            json!({"fields": ["base", "show_labels"]})
        );

        let applied = backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token, "plan": plan("overwrite")}),
        )
        .expect("apply");
        assert_eq!(applied["type"], json!("applied"));
        assert_eq!(
            applied["sections"].as_array().map(Vec::len),
            Some(names.len())
        );
        // The window positions apply at the next launch.
        assert_eq!(applied["restart_needed"], json!(true));
        assert_eq!(hub.backups.pending(), None, "apply drops the token");
        let view = settings(&hub);
        assert_eq!(view["general"]["theme"], json!("light"));
        assert_eq!(view["time"]["ntp_server"], json!("time.google.com"));
        assert_eq!(view["map"]["base"], json!("terrain"));
        assert_eq!(view["sources"].as_array().map(Vec::len), Some(4));
        assert_eq!(view["workspace"]["live_span_s"], json!(900));
        assert_eq!(view["window"]["windows"]["main"]["width"], json!(2984));
        assert_eq!(epochs(&hub), ["IU.TATO.00.BHZ", "TW.NACB..BHZ"]);

        // Export every section: the fixture's data comes back.
        let out = dir.join("all.json.gz");
        let exported = backup(
            &hub,
            "main",
            json!({"type": "export", "sections": names, "path": out}),
        )
        .expect("export");
        assert_eq!(exported["type"], json!("exported"));
        assert_eq!(exported["path"], json!(out.to_string_lossy()));
        assert_eq!(exported["sections"], json!(names));
        assert_eq!(exported["redacted"], json!([]));
        let size = std::fs::metadata(&out).expect("written").len();
        assert_eq!(exported["bytes"], json!(size));
        let written = read_json(&out);
        let original = read_json(&fixture());
        assert_eq!(written["format"], json!("quakeneko-settings"));
        assert_eq!(written["app_version"], json!(qn_engine::version()));
        for name in &names {
            let (got, want) = (&written["sections"][name], &original["sections"][name]);
            if *name == "responses" {
                // Exported in key order (net, sta, loc, cha, start).
                let mut got = got["data"].clone();
                let mut want = want["data"].clone();
                for doc in [&mut got, &mut want] {
                    doc["epochs"]
                        .as_array_mut()
                        .expect("epochs")
                        .sort_by_key(|e| e["nslc"].as_str().unwrap_or_default().to_owned());
                }
                assert!(same(&got, &want), "responses:\n{got}\n{want}");
            } else {
                assert!(same(got, want), "{name}:\n{got}\n{want}");
            }
        }

        // Its preview changes nothing, so nothing is ticked.
        let (token, preview) = preview_token(&hub, &out);
        for name in &names {
            let s = section(&preview, name);
            assert_eq!(s["importable"], json!(true), "{s}");
            assert_eq!(s["selected"], json!(false), "{s}");
        }
        let before = settings(&hub);
        let at = revision(&hub);
        let applied = backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token, "plan": plan("overwrite")}),
        )
        .expect("apply again");
        for s in applied["sections"].as_array().expect("sections") {
            assert_eq!(
                (&s["added"], &s["changed"], &s["removed"]),
                (&json!(0), &json!(0), &json!(0)),
                "{s}"
            );
        }
        assert_eq!(applied["restart_needed"], json!(false));
        assert!(same(&settings(&hub), &before));
        assert_eq!(revision(&hub), at + 1, "one store write");
        assert_eq!(epochs(&hub), ["IU.TATO.00.BHZ", "TW.NACB..BHZ"]);

        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }

    /// The `config` notice at `revision` and the `responses` notice at the
    /// same revision, in either order.
    fn notices_at(rx: &Receiver<Value>, revision: u64) -> (Value, Value) {
        let started = Instant::now();
        let (mut config, mut responses) = (None, None);
        while config.is_none() || responses.is_none() {
            let left = Duration::from_secs(5).saturating_sub(started.elapsed());
            let notice = rx
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no config and responses notices at {revision}"));
            if notice["type"] == json!("config") && notice["config"]["revision"] == json!(revision)
            {
                config = Some(notice["config"].clone());
            } else if notice["type"] == json!("responses") && notice["revision"] == json!(revision)
            {
                responses = Some(notice["summary"].clone());
            }
        }
        (config.expect("config"), responses.expect("responses"))
    }

    /// An import from a manual window reaches every window: one store write
    /// (both notices carry its revision), no notice from the command.
    #[test]
    fn apply_from_a_file_window_updates_every_window() {
        let hub = smoke_hub();
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        file.subscribe_events(&label, file_page)
            .expect("manual subscribes");

        let preview =
            backup(&hub, &label, json!({"type": "preview", "path": fixture()})).expect("preview");
        let token = preview["token"].clone();
        let applied = backup(
            &hub,
            &label,
            json!({"type": "apply", "token": token,
                   "plan": {"general": "overwrite", "map": "overwrite", "responses": "merge"}}),
        )
        .expect("apply");
        let sections: Vec<&str> = applied["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .map(|s| s["section"].as_str().expect("name"))
            .collect();
        assert_eq!(sections, ["general", "map", "responses"]);
        assert_eq!(applied["restart_needed"], json!(false));
        let at = revision(&hub);
        for rx in [&main_rx, &file_rx] {
            let (config, summary) = notices_at(rx, at);
            assert_eq!(config["general"]["theme"], json!("light"));
            assert_eq!(config["map"]["base"], json!("terrain"));
            assert_eq!(summary["epoch_count"], json!(2));
        }

        // An unknown window is refused.
        let err = backup(&hub, "manual-99", json!({"type": "inventory"})).expect_err("unknown");
        assert!(err.contains("manual-99"), "{err}");
        hub.shutdown_all();
    }

    /// The first `config` notice whose `workspace` revision is `revision`.
    fn config_with_workspace_at(rx: &Receiver<Value>, revision: u64) -> Option<Value> {
        let started = Instant::now();
        loop {
            let left = Duration::from_secs(5).saturating_sub(started.elapsed());
            let notice = rx.recv_timeout(left).ok()?;
            if notice["type"] == json!("config")
                && notice["config"]["section_revisions"]["workspace"] == json!(revision)
            {
                return Some(notice["config"].clone());
            }
        }
    }

    /// An import of the layout alone still reaches every window (docs/
    /// STATE.md P20): a commit of only `workspace` sends no `config` notice
    /// by itself, so the hub sends the view, whose workspace revision tells
    /// the main window to load its layout again.
    #[test]
    fn apply_of_the_workspace_alone_reaches_every_window() {
        let hub = smoke_hub();
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        file.subscribe_events(&label, file_page)
            .expect("manual subscribes");

        let preview =
            backup(&hub, &label, json!({"type": "preview", "path": fixture()})).expect("preview");
        let applied = backup(
            &hub,
            &label,
            json!({"type": "apply", "token": preview["token"],
                   "plan": {"workspace": "overwrite"}}),
        )
        .expect("apply");
        assert_eq!(applied["sections"][0]["section"], json!("workspace"));
        let view = hub.shared.config.view_with(true).expect("view");
        let at = view.section_revisions["workspace"];
        assert_eq!(at, view.revision);
        assert_eq!(
            view.workspace.expect("workspace")["live_span_s"],
            json!(900)
        );
        for rx in [&main_rx, &file_rx] {
            let config = config_with_workspace_at(rx, at).expect("a config notice");
            assert!(config.get("workspace").is_none(), "{config}");
        }
        hub.shutdown_all();
    }

    /// The main window's save that was on its way while another window
    /// imported the layout is refused, and the imported layout stays
    /// (docs/STATE.md P20): the save carries the `workspace` revision the
    /// window last loaded, which the import replaced.
    #[test]
    fn a_layout_save_from_before_an_import_is_refused() {
        let hub = smoke_hub();
        let (label, _file) = hub.create_manual_shell().expect("manual starts");
        let set = |patch: Value, base: u64| {
            crate::commands::config::run(
                &hub.live,
                "main",
                serde_json::from_value(json!({
                    "type": "set", "section": "workspace", "patch": patch,
                    "base_revision": base,
                }))
                .expect("command"),
            )
        };
        let loaded = set(json!({"live_span_s": 120}), 0).expect("first save");
        let base = loaded.section_revisions["workspace"];
        assert_eq!(base, loaded.revision, "the reply is its own commit");

        let preview =
            backup(&hub, &label, json!({"type": "preview", "path": fixture()})).expect("preview");
        backup(
            &hub,
            &label,
            json!({"type": "apply", "token": preview["token"],
                   "plan": {"workspace": "overwrite"}}),
        )
        .expect("apply");
        let at = revision(&hub);

        let err = set(json!({"live_span_s": 60}), base).expect_err("stale");
        assert!(err.starts_with("stale_revision"), "{err}");
        let view = hub.shared.config.view_with(true).expect("view");
        assert_eq!(view.revision, at, "nothing was written");
        assert_eq!(
            view.workspace.expect("workspace")["live_span_s"],
            json!(900)
        );

        // Loaded again, the window saves on top of the import.
        let saved = set(json!({"live_span_s": 60}), at).expect("save");
        assert_eq!(saved.section_revisions["workspace"], saved.revision);
        hub.shutdown_all();
    }

    /// One failing section, found while validating or while writing, leaves
    /// every section as it was; the token stays for a smaller plan.
    #[test]
    fn apply_is_atomic_when_one_section_fails() {
        let hub = smoke_hub();
        let dir = temp_dir("atomic");
        // The fixture, with one response epoch whose index disagrees with
        // its epoch. Every other section is valid, and comes first.
        let mut sections = read_json(&fixture())["sections"].clone();
        sections["responses"]["data"]["epochs"][0]["nslc"] = json!("XX.BAD.--.BHZ");
        let path = dir.join("broken.json");
        write_archive(&path, sections);

        let (token, preview) = preview_token(&hub, &path);
        let responses = section(&preview, "responses");
        assert_eq!(responses["importable"], json!(false), "{responses}");
        assert_eq!(responses["selected"], json!(false));
        assert_eq!(section(&preview, "general")["importable"], json!(true));

        let before = settings(&hub);
        let at = revision(&hub);
        let err = backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token, "plan": plan("overwrite")}),
        )
        .expect_err("responses is invalid");
        assert!(err.contains("responses"), "{err}");
        assert!(same(&settings(&hub), &before), "nothing changed");
        assert_eq!(revision(&hub), at);
        assert!(epochs(&hub).is_empty());
        assert_eq!(hub.backups.pending().as_deref(), Some(token.as_str()));

        // A section that fails while it is written: the stored `window` is
        // from a newer build, so its import is refused inside the write,
        // after `general` was written.
        hub.shared
            .store
            .write(|tx| tx.put_section("window", 99, &json!({"future": true})))
            .expect("newer window");
        let at = revision(&hub);
        let err = backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token,
                   "plan": {"general": "overwrite", "window": "overwrite"}}),
        )
        .expect_err("window is read-only");
        assert!(err.contains("window"), "{err}");
        assert_eq!(revision(&hub), at);
        assert_eq!(settings(&hub)["general"], before["general"]);

        // The token stays: a plan without the failing sections applies.
        let applied = backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token,
                   "plan": {"general": "overwrite", "map": "overwrite", "responses": "skip"}}),
        )
        .expect("smaller plan");
        assert_eq!(applied["sections"].as_array().map(Vec::len), Some(2));
        assert_eq!(settings(&hub)["general"]["theme"], json!("light"));
        assert_eq!(revision(&hub), at + 1);
        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }

    /// Credentials in source URLs never reach the file; the reply names the
    /// sources they were removed from, and the store keeps them.
    #[test]
    fn export_redacts_url_userinfo() {
        let hub = smoke_hub();
        let dir = temp_dir("redact");
        for source in [
            json!({"id": "private", "name": "Private", "protocol": "seedlink",
                   "endpoint": "user:secret@127.0.0.1:18000",
                   "fdsn": "https://user:secret@fdsn.example/"}),
            json!({"id": "public", "name": "Public", "protocol": "fdsn",
                   "endpoint": "https://open.example/fdsnws"}),
        ] {
            let cmd: ConfigCommand =
                serde_json::from_value(json!({"type": "source_upsert", "source": source}))
                    .expect("command");
            hub.shared.config.apply(cmd).expect("source");
        }

        let out = dir.join("sources.json.gz");
        let reply = backup(
            &hub,
            "main",
            json!({"type": "export", "sections": ["sources"], "path": out}),
        )
        .expect("export");
        assert_eq!(reply["redacted"], json!(["private"]));
        let text = serde_json::to_string(&read_json(&out)).expect("text");
        assert!(!text.contains("secret") && !text.contains("user"), "{text}");
        let written = read_json(&out);
        let sources = written["sections"]["sources"]["data"]["sources"]
            .as_array()
            .expect("sources");
        let private = sources
            .iter()
            .find(|s| s["id"] == json!("private"))
            .expect("private");
        assert_eq!(private["endpoint"], json!("127.0.0.1:18000"));
        assert_eq!(private["fdsn"], json!("https://fdsn.example/"));
        let public = sources
            .iter()
            .find(|s| s["id"] == json!("public"))
            .expect("public");
        assert_eq!(public["endpoint"], json!("https://open.example/fdsnws"));

        // The store keeps what the user typed.
        let view = hub.shared.config.view().expect("view");
        let stored = view
            .sources
            .iter()
            .find(|s| s.id == "private")
            .expect("stored");
        assert_eq!(stored.fdsn, "https://user:secret@fdsn.example/");

        // Without `sources` nothing is redacted.
        let reply = backup(
            &hub,
            "main",
            json!({"type": "export", "sections": ["map"], "path": dir.join("map.json.gz")}),
        )
        .expect("export map");
        assert_eq!(reply["redacted"], json!([]));
        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }

    /// A section from a newer build is shown, disabled and refused; the
    /// others stay importable.
    #[test]
    fn newer_schema_section_is_reported_and_refused() {
        let hub = smoke_hub();
        let dir = temp_dir("newer");
        let path = dir.join("newer.json");
        write_archive(
            &path,
            json!({
                "general": {"schema": 1, "data": {"theme": "light"}},
                "map": {"schema": 2, "data": {"base": "terrain"}},
                "future_thing": {"schema": 1, "data": {}},
            }),
        );
        let (token, preview) = preview_token(&hub, &path);
        let map = section(&preview, "map");
        assert_eq!(map["known"], json!(true));
        assert_eq!(map["importable"], json!(false));
        assert_eq!(map["selected"], json!(false));
        assert_eq!(map["problems"][0]["code"], json!("newer_schema"), "{map}");
        assert_eq!(map["problems"][0]["severity"], json!("error"));
        let unknown = section(&preview, "future_thing");
        assert_eq!(unknown["known"], json!(false));
        assert_eq!(unknown["problems"][0]["code"], json!("unknown_section"));
        assert_eq!(unknown["problems"][0]["severity"], json!("warning"));
        assert_eq!(unknown["summary"], json!({"kind": "empty"}));
        // A disabled section is still summarised from the file.
        assert_eq!(map["summary"], json!({"kind": "map", "base": "terrain"}));
        assert_eq!(section(&preview, "general")["selected"], json!(true));

        let at = revision(&hub);
        let err = backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token,
                   "plan": {"general": "overwrite", "map": "overwrite"}}),
        )
        .expect_err("map is newer");
        assert!(err.contains("newer"), "{err}");
        assert_eq!(revision(&hub), at);
        assert_eq!(settings(&hub)["general"]["theme"], json!("dark"));
        backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token, "plan": {"general": "overwrite"}}),
        )
        .expect("general alone");
        assert_eq!(settings(&hub)["general"]["theme"], json!("light"));
        assert_eq!(settings(&hub)["map"]["base"], json!("standard"));
        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }

    /// One preview at a time: `discard` and a newer preview drop a token.
    /// `apply` with an unknown or expired token is an error; `discard` of one
    /// replies `discarded` (it is the page's Cancel) and keeps a newer token.
    #[test]
    fn tokens_are_dropped_by_discard_a_newer_preview_or_expiry() {
        let hub = smoke_hub();
        let (token, _) = preview_token(&hub, &fixture());
        let discarded =
            backup(&hub, "main", json!({"type": "discard", "token": token})).expect("discard");
        assert_eq!(discarded, json!({"type": "discarded"}));
        assert_eq!(hub.backups.pending(), None);
        let apply = |token: &str| {
            backup(
                &hub,
                "main",
                json!({"type": "apply", "token": token, "plan": {"map": "overwrite"}}),
            )
        };
        let err = apply(&token).expect_err("discarded");
        assert!(err.contains("preview the file again"), "{err}");
        let discard = |token: &str| {
            backup(&hub, "main", json!({"type": "discard", "token": token})).expect("discard")
        };
        assert_eq!(
            discard(&token),
            json!({"type": "discarded"}),
            "a second discard"
        );
        assert_eq!(discard("not-a-token"), json!({"type": "discarded"}));
        assert!(apply("not-a-token").is_err());

        let (first, _) = preview_token(&hub, &fixture());
        let (second, _) = preview_token(&hub, &fixture());
        // Cancelling the replaced preview leaves the newer one in place.
        assert_eq!(discard(&first), json!({"type": "discarded"}));
        assert_eq!(hub.backups.pending().as_deref(), Some(second.as_str()));
        assert!(apply(&first).is_err(), "replaced by the newer preview");
        apply(&second).expect("the newer one applies");
        assert_eq!(settings(&hub)["map"]["base"], json!("terrain"));

        // An expired token is refused and nothing changes.
        let quick = BackupTokens::with_ttl(Duration::ZERO);
        let path = fixture().to_string_lossy().into_owned();
        let preview: BackupCommand =
            serde_json::from_value(json!({"type": "preview", "path": path})).expect("cmd");
        let Ok(BackupReply::Preview { token, .. }) = run(&hub.shared, &quick, preview, &NoDialogs)
        else {
            panic!("preview");
        };
        let at = revision(&hub);
        let apply: BackupCommand = serde_json::from_value(
            json!({"type": "apply", "token": token, "plan": {"general": "overwrite"}}),
        )
        .expect("cmd");
        let err = run(&hub.shared, &quick, apply, &NoDialogs).expect_err("expired");
        assert!(err.contains("expired"), "{err}");
        assert_eq!(revision(&hub), at);
        // A discard after expiry is still `discarded`.
        let preview: BackupCommand =
            serde_json::from_value(json!({"type": "preview", "path": path})).expect("cmd");
        let Ok(BackupReply::Preview { token, .. }) = run(&hub.shared, &quick, preview, &NoDialogs)
        else {
            panic!("preview");
        };
        let discard: BackupCommand =
            serde_json::from_value(json!({"type": "discard", "token": token})).expect("cmd");
        assert_eq!(
            run(&hub.shared, &quick, discard, &NoDialogs),
            Ok(BackupReply::Discarded)
        );
        hub.shutdown_all();
    }

    /// Downloaded epochs are exported only when asked for; an import follows
    /// the `origin` rule (format 4.14).
    #[test]
    fn responses_export_respects_downloads_and_imports_by_origin() {
        let hub = smoke_hub();
        let dir = temp_dir("responses");
        insert_epoch(&hub, "QNAA", ResponseOrigin::User);
        insert_epoch(&hub, "QNBB", ResponseOrigin::Fdsn);
        let export = |name: &str, downloads: bool| {
            let path = dir.join(name);
            backup(
                &hub,
                "main",
                json!({"type": "export", "sections": ["responses"],
                       "include_downloaded_responses": downloads, "path": path}),
            )
            .expect("export");
            let data = read_json(&path)["sections"]["responses"]["data"].clone();
            let stations: Vec<String> = data["epochs"]
                .as_array()
                .expect("epochs")
                .iter()
                .map(|e| format!("{} {}", e["nslc"].as_str().unwrap_or(""), e["origin"]))
                .collect();
            (path, data["include_downloaded"].clone(), stations)
        };
        let (mine, flag, stations) = export("mine.json.gz", false);
        assert_eq!(flag, json!(false));
        assert_eq!(stations, [r#"XQ.QNAA.00.HHZ "user""#]);
        let (all, flag, stations) = export("all.json.gz", true);
        assert_eq!(flag, json!(true));
        assert_eq!(
            stations,
            [r#"XQ.QNAA.00.HHZ "user""#, r#"XQ.QNBB.00.HHZ "fdsn""#]
        );

        // Another store: one download and one import of its own.
        hub.shared.responses.clear().expect("clear");
        insert_epoch(&hub, "QNCC", ResponseOrigin::Fdsn);
        insert_epoch(&hub, "QNDD", ResponseOrigin::User);
        // overwrite with a file of imports only: the local imports go, the
        // local download stays.
        let (token, _) = preview_token(&hub, &mine);
        backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token, "plan": {"responses": "overwrite"}}),
        )
        .expect("overwrite");
        assert_eq!(epochs(&hub), ["XQ.QNAA.00.HHZ", "XQ.QNCC.00.HHZ"]);
        // merge adds the file's download.
        let (token, preview) = preview_token(&hub, &all);
        assert_eq!(
            section(&preview, "responses")["diff"],
            json!({"added": 1, "changed": 0, "removed": 0, "unchanged": 1})
        );
        backup(
            &hub,
            "main",
            json!({"type": "apply", "token": token, "plan": {"responses": "merge"}}),
        )
        .expect("merge");
        assert_eq!(
            epochs(&hub),
            ["XQ.QNAA.00.HHZ", "XQ.QNBB.00.HHZ", "XQ.QNCC.00.HHZ"]
        );
        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }

    /// `path: null` opens the dialogs: the save dialog proposes the
    /// conventional name, and closing either dialog replies `cancelled`.
    #[test]
    fn null_paths_open_the_dialogs_and_closing_them_cancels() {
        let hub = smoke_hub();
        let dir = temp_dir("dialogs");
        let export: BackupCommand =
            serde_json::from_value(json!({"type": "export", "sections": ["map"], "path": null}))
                .expect("cmd");
        let preview: BackupCommand =
            serde_json::from_value(json!({"type": "preview", "path": null})).expect("cmd");

        let closed = FakeDialogs::default();
        assert_eq!(
            hub.backup("main", export.clone(), &closed),
            Ok(BackupReply::Cancelled)
        );
        assert_eq!(
            hub.backup("main", preview.clone(), &closed),
            Ok(BackupReply::Cancelled)
        );
        let asked = closed.asked.borrow().clone();
        assert_eq!(asked.len(), 2);
        let name = &asked[0];
        assert!(
            name.starts_with("quakeneko-") && name.ends_with(".json.gz") && name.len() == 31,
            "{name}"
        );
        assert_eq!(asked[1], "open");
        assert_eq!(hub.backups.pending(), None);

        let path = dir.join("picked.json.gz");
        let picked = FakeDialogs {
            save: Some(path.clone()),
            open: Some(path.clone()),
            ..FakeDialogs::default()
        };
        let reply = hub.backup("main", export, &picked).expect("export");
        let BackupReply::Exported { path: written, .. } = reply else {
            panic!("exported: {reply:?}");
        };
        assert_eq!(written, path.to_string_lossy());
        let reply = hub.backup("main", preview, &picked).expect("preview");
        let BackupReply::Preview { file, sections, .. } = reply else {
            panic!("preview: {reply:?}");
        };
        assert_eq!(file.name, "picked.json.gz");
        assert_eq!(sections.len(), 1);
        assert!(hub.backups.pending().is_some());
        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }
}
