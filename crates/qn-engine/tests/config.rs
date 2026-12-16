//! The settings sections and `ConfigStore` (docs/SETTINGS_FORMAT.md section 4,
//! docs/STATE.md P6): the rules of every section, normalisation, the keyed
//! merges, built-ins, history pruning, `needs_apply`, legacy import, `set`,
//! the fixtures and the archive round trip with the real codecs. Everything
//! runs on in-memory stores; nothing touches the network.

use std::collections::BTreeMap;

use qn_engine::MonitorSettings;
use qn_engine::config::{
    self, ConfigCommand, ConfigError, ConfigStore, ConfigView, LegacySection,
    MONITOR_MAGNITUDE_RANGE, MONITOR_STEP_RANGE, MONITOR_WINDOW_RANGE, SpectroDb, SpectroDbMode,
    Theme, codecs, default_sections, legacy, redacted_source_ids,
};
use qn_engine::sources::{active_signature, builtin_sources};
use qn_store::{
    ARCHIVE_FORMAT, ApplyError, Archive, ArchiveOptions, ImportMode, ImportPlan, ProblemCode,
    SectionCodec, Store, apply, export, preview, read_archive,
};
use serde_json::{Map, Value, json};

// ---------------------------------------------------------------- helpers

fn fixture(path: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/settings/{path}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn legacy_storage(name: &str) -> BTreeMap<String, String> {
    serde_json::from_slice(&fixture(&format!("legacy/{name}"))).expect("key → string map")
}

fn store() -> ConfigStore {
    ConfigStore::new(Store::in_memory().expect("in-memory store"))
}

fn codec(name: &str) -> &'static dyn SectionCodec {
    codecs()
        .into_iter()
        .find(|c| c.name() == name)
        .unwrap_or_else(|| panic!("no codec {name}"))
}

/// Equal JSON, with numbers compared as `f64` (`30` equals `30.0`).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

#[track_caller]
fn assert_same(a: &Value, b: &Value, what: &str) {
    assert!(same(a, b), "{what}:\n  got: {a:#}\n want: {b:#}");
}

fn archive(sections: Value) -> Archive {
    read_archive(
        &serde_json::to_vec(&json!({
            "format": ARCHIVE_FORMAT,
            "version": 1,
            "app_version": "26.1.0-test",
            "created": "2026-12-15T02:36:12Z",
            "sections": sections,
        }))
        .expect("json"),
    )
    .expect("archive reads")
}

fn env(data: Value) -> Value {
    json!({ "schema": 1, "data": data })
}

fn plan(entries: &[(&str, ImportMode)]) -> ImportPlan {
    entries.iter().map(|(n, m)| ((*n).to_owned(), *m)).collect()
}

fn stored(cs: &ConfigStore, section: &str) -> Value {
    cs.store()
        .section(section)
        .expect("read")
        .map(|s| s.data)
        .unwrap_or(Value::Null)
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        other => panic!("not an object: {other}"),
    }
}

fn set(cs: &ConfigStore, section: &str, patch: Value) -> Result<ConfigView, ConfigError> {
    cs.apply(ConfigCommand::Set {
        section: section.into(),
        patch: obj(patch),
    })
}

fn upsert(cs: &ConfigStore, source: Value) -> Result<ConfigView, ConfigError> {
    cs.apply(ConfigCommand::SourceUpsert { source })
}

fn custom_source(id: &str) -> Value {
    json!({
        "id": id, "name": format!("Custom {id}"), "protocol": "seedlink",
        "endpoint": format!("{id}.example:18000"), "fdsn": format!("https://{id}.example"),
        "filter": "XX.*.*.BHZ",
    })
}

fn source_ids(view: &ConfigView) -> Vec<&str> {
    view.sources.iter().map(|s| s.id.as_str()).collect()
}

// --------------------------------------------------------------- defaults

#[test]
fn defaults_fixture_equals_the_default_impls() {
    let defaults = read_archive(&fixture("defaults-v1.json")).expect("plain JSON archive");
    assert!(!defaults.compressed);
    let ours = default_sections();
    let names: Vec<&str> = defaults.sections.iter().map(|s| s.name.as_str()).collect();
    let mut expected: Vec<&str> = codecs().iter().map(|c| c.name()).collect();
    expected.sort_unstable();
    assert_eq!(names, expected, "one entry per section");
    for section in &defaults.sections {
        assert_eq!(section.schema, Some(1), "{}", section.name);
        assert_same(&ours[section.name.as_str()], &section.data, &section.name);
        assert!(
            codec(&section.name).validate(&section.data).is_ok(),
            "{} defaults validate",
            section.name
        );
    }
    // The three things the format names.
    assert_same(
        &defaults.section("monitor").expect("monitor").data,
        &serde_json::to_value(MonitorSettings::default()).expect("json"),
        "MonitorSettings::default()",
    );
    let builtins: Vec<Value> = builtin_sources()
        .iter()
        .map(|s| config::source_doc(s).expect("json"))
        .collect();
    assert_same(
        &defaults.section("sources").expect("sources").data,
        &json!({ "sources": builtins }),
        "builtin_sources()",
    );
    let rows = &defaults.section("workspace").expect("workspace").data["rows"];
    let taiwan: Vec<String> = qn_engine::taiwan_bhz()
        .iter()
        .map(ToString::to_string)
        .collect();
    let row_nslcs: Vec<&str> = rows
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|r| r["nslc"].as_str())
        .collect();
    assert_eq!(row_nslcs, taiwan, "defaultRows() is taiwan_bhz()");

    // A fresh store shows exactly these defaults.
    let view = store().view().expect("view");
    assert_eq!(view.monitor, MonitorSettings::default());
    assert_eq!(view.sources, builtin_sources());
    assert_same(
        &serde_json::to_value(&view.display).expect("json"),
        &ours["display"],
        "view.display",
    );
    assert_eq!(view.legacy_pending, config::LEGACY_SECTIONS.to_vec());
    assert!(view.read_only_sections.is_empty() && !view.needs_apply);
    assert_eq!(view.builtin_ids, ["earthscope-tw", "exptech-studio"]);
    assert!(view.workspace.is_none());
    // Exported by default: everything but `window`.
    let not_default: Vec<&str> = codecs()
        .iter()
        .filter(|c| !c.default_export())
        .map(|c| c.name())
        .collect();
    assert_eq!(not_default, ["window"]);
}

/// An import into an in-memory store is lost at exit, so the page deletes
/// its old keys only when the view says the store is a file (docs/STATE.md
/// C7).
#[test]
fn the_view_says_whether_the_store_is_on_disk() {
    let memory = store().view().expect("view");
    assert!(!memory.store_durable);
    let json = serde_json::to_value(&memory).expect("json");
    assert_eq!(json["store_durable"], json!(false));

    let dir = std::env::temp_dir().join(format!("qn-engine-config-durable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let disk = ConfigStore::new(Store::open(dir.join("quakeneko.db")).expect("open"));
    let view = disk.view().expect("view");
    assert!(view.store_durable);
    assert_eq!(view.legacy_pending, config::LEGACY_SECTIONS.to_vec());
    drop(disk);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn limits_monitor_equals_monitor_settings_validate() {
    let ok = |s: MonitorSettings| s.validate().is_ok();
    let base = MonitorSettings::default();
    for (lo, hi, set) in [
        (
            MONITOR_STEP_RANGE.0,
            MONITOR_STEP_RANGE.1,
            (|s: &mut MonitorSettings, v| s.step_s = v) as fn(&mut MonitorSettings, f64),
        ),
        (MONITOR_WINDOW_RANGE.0, MONITOR_WINDOW_RANGE.1, |s, v| {
            s.window_s = v
        }),
        (
            MONITOR_MAGNITUDE_RANGE.0,
            MONITOR_MAGNITUDE_RANGE.1,
            |s, v| s.notify_magnitude = v,
        ),
    ] {
        for (v, accepted) in [
            (lo, true),
            (hi, true),
            (lo - 1e-9, false),
            (hi + 1e-9, false),
        ] {
            let mut s = base.clone();
            set(&mut s, v);
            assert_eq!(ok(s), accepted, "{v} in [{lo}, {hi}]");
        }
    }
    let limits = store().view().expect("view").limits.monitor;
    assert_eq!(limits.step_s, [MONITOR_STEP_RANGE.0, MONITOR_STEP_RANGE.1]);
    assert_eq!(
        limits.window_s,
        [MONITOR_WINDOW_RANGE.0, MONITOR_WINDOW_RANGE.1]
    );
    assert_eq!(
        limits.notify_magnitude,
        [MONITOR_MAGNITUDE_RANGE.0, MONITOR_MAGNITUDE_RANGE.1]
    );
}

// ------------------------------------------------------------------ rules

/// `(code, path)` of each problem, or empty when the data validates.
fn problems_of(section: &str, data: Value) -> Vec<(ProblemCode, Option<String>)> {
    match codec(section).validate(&data) {
        Ok(()) => Vec::new(),
        Err(problems) => problems
            .into_iter()
            .map(|p| {
                assert_eq!(p.section.as_deref(), Some(section), "{p:?}");
                (p.code, p.path)
            })
            .collect(),
    }
}

/// `(section, data, expected (code, path) problems)`.
type Case = (&'static str, Value, Vec<(ProblemCode, &'static str)>);

#[test]
fn every_section_rule_is_checked() {
    use ProblemCode::{DuplicateKey as Dup, InvalidSection as Sec, InvalidValue as Val};
    let long = "x".repeat(65);
    let src = |patch: Value| {
        let mut s = obj(custom_source("src-a"));
        s.extend(obj(patch));
        json!({ "sources": [Value::Object(s)] })
    };
    #[rustfmt::skip]
    let cases: Vec<Case> = vec![
        // general
        ("general", json!({ "locale": "ja", "timezone": "utc", "theme": "dark" }), vec![]),
        ("general", json!({ "locale": "fr" }), vec![(Val, "locale")]),
        ("general", json!({ "timezone": "Asia/Taipei" }), vec![(Val, "timezone")]),
        ("general", json!({ "theme": "blue", "run_in_background": "yes" }), vec![(Val, "theme"), (Val, "run_in_background")]),
        // time
        ("time", json!({ "ntp_server": null }), vec![]),
        ("time", json!({ "ntp_server": "time.google.com" }), vec![]),
        ("time", json!({ "ntp_server": "ntp.example:123" }), vec![]),
        ("time", json!({ "ntp_server": "192.168.1.10" }), vec![]),
        ("time", json!({ "ntp_server": "[2001:db8::1]:123" }), vec![]),
        ("time", json!({ "ntp_server": "2001:db8::1" }), vec![]),
        ("time", json!({ "ntp_server": "" }), vec![(Val, "ntp_server")]),
        ("time", json!({ "ntp_server": "time host" }), vec![(Val, "ntp_server")]),
        ("time", json!({ "ntp_server": "https://time.google.com" }), vec![(Val, "ntp_server")]),
        ("time", json!({ "ntp_server": "host:0" }), vec![(Val, "ntp_server")]),
        ("time", json!({ "ntp_server": "host:70000" }), vec![(Val, "ntp_server")]),
        ("time", json!({ "ntp_server": 123 }), vec![(Val, "ntp_server")]),
        // sources
        ("sources", src(json!({})), vec![]),
        ("sources", json!({ "sources": {} }), vec![(Val, "sources")]),
        ("sources", json!({ "sources": [7] }), vec![(Val, "sources[0]")]),
        ("sources", json!({ "sources": [{ "name": "No id", "endpoint": "h:1" }] }), vec![(Val, "sources[0].id")]),
        ("sources", src(json!({ "id": "a b" })), vec![(Val, "sources[0].id")]),
        ("sources", src(json!({ "id": long })), vec![(Val, "sources[0].id")]),
        ("sources", src(json!({ "name": "  " })), vec![(Val, "sources[0].name")]),
        ("sources", src(json!({ "name": "n".repeat(101) })), vec![(Val, "sources[0].name")]),
        ("sources", src(json!({ "protocol": "http" })), vec![(Val, "sources[0].protocol")]),
        ("sources", src(json!({ "poll_secs": 0 })), vec![(Val, "sources[0].poll_secs")]),
        ("sources", src(json!({ "poll_secs": 3601 })), vec![(Val, "sources[0].poll_secs")]),
        ("sources", src(json!({ "poll_secs": 3600 })), vec![]),
        ("sources", src(json!({ "poll_secs": "10" })), vec![(Val, "sources[0].poll_secs")]),
        ("sources", src(json!({ "endpoint": "" })), vec![(Val, "sources[0].endpoint")]),
        ("sources", src(json!({ "enabled": "yes" })), vec![(Val, "sources[0].enabled")]),
        ("sources", src(json!({ "fdsn": 5 })), vec![(Val, "sources[0].fdsn")]),
        ("sources", src(json!({ "streams": ["TW.NACB..BHZ", "TW.NACB"] })), vec![(Val, "sources[0].streams[1]")]),
        ("sources", src(json!({ "streams": "TW.NACB..BHZ" })), vec![(Val, "sources[0].streams")]),
        ("sources", json!({ "sources": [custom_source("a"), custom_source("a")] }), vec![(Dup, "sources[1].id")]),
        // subscriptions
        ("subscriptions", json!({ "pinned": ["JP.YOJ..BHZ"], "unpinned": ["TW.NACB.--.BHE"] }), vec![]),
        ("subscriptions", json!({ "pinned": ["TW.NACB"] }), vec![(Val, "pinned[0]")]),
        ("subscriptions", json!({ "pinned": ["tw.nacb..bhz"], "unpinned": ["TW.NACB.--.BHZ"] }), vec![(Val, "unpinned[0]")]),
        ("subscriptions", json!({ "pinned": "TW.NACB..BHZ" }), vec![(Val, "pinned")]),
        // stations
        ("stations", json!({ "history_selection": ["earthscope-tw-fdsn|TW.NACB"], "picker_mode": "list", "favourites": ["TW.NACB"] }), vec![]),
        ("stations", json!({ "history_selection": ["TW.NACB"] }), vec![(Val, "history_selection[0]")]),
        ("stations", json!({ "history_selection": ["src|NACB"] }), vec![(Val, "history_selection[0]")]),
        ("stations", json!({ "picker_mode": "grid" }), vec![(Val, "picker_mode")]),
        // monitor
        ("monitor", json!({ "step_s": 600, "window_s": 30, "notify_magnitude": -5 }), vec![]),
        ("monitor", json!({ "step_s": 0 }), vec![(Val, "step_s")]),
        ("monitor", json!({ "step_s": 0.5 }), vec![(Val, "step_s")]),
        ("monitor", json!({ "window_s": 4000 }), vec![(Val, "window_s")]),
        ("monitor", json!({ "notify_magnitude": 10.5 }), vec![(Val, "notify_magnitude")]),
        ("monitor", json!({ "sound": "yes" }), vec![(Val, "sound")]),
        ("monitor", json!({ "exclude": ["TW.ELD", "not a code"] }), vec![(Val, "exclude[1]")]),
        // locate
        ("locate", json!({ "method": "sta_lta", "model": "tw_ps_h14", "station_terms": false }), vec![]),
        ("locate", json!({ "model": "taiwan_1d" }), vec![]),
        ("locate", json!({ "model": "swarm_default" }), vec![]),
        ("locate", json!({ "method": "magic" }), vec![(Val, "method")]),
        ("locate", json!({ "model": "iasp91" }), vec![(Val, "model")]),
        ("locate", json!({ "model": "Taiwan H14 1-D" }), vec![(Val, "model")]),
        // display
        ("display", json!({ "row_height_px": 16, "startup_span_s": 86400, "spectro_window_s": 64 }), vec![]),
        ("display", json!({ "row_height_px": null, "spectro_window_s": 0.25 }), vec![]),
        ("display", json!({ "row_height_px": 15 }), vec![(Val, "row_height_px")]),
        ("display", json!({ "row_height_px": 2001 }), vec![(Val, "row_height_px")]),
        ("display", json!({ "row_height_px": 48.5 }), vec![(Val, "row_height_px")]),
        ("display", json!({ "startup_span_s": 0 }), vec![(Val, "startup_span_s")]),
        ("display", json!({ "startup_span_s": 86401 }), vec![(Val, "startup_span_s")]),
        ("display", json!({ "spectro_db": { "mode": "manual", "min": 40, "max": 40 } }), vec![(Val, "spectro_db")]),
        ("display", json!({ "spectro_db": { "min": -241 } }), vec![(Val, "spectro_db.min")]),
        ("display", json!({ "spectro_db": { "mode": "loud" } }), vec![(Val, "spectro_db")]),
        ("display", json!({ "spectro_window_s": 0.2 }), vec![(Val, "spectro_window_s")]),
        ("display", json!({ "spectro_palette": "rainbow" }), vec![(Val, "spectro_palette")]),
        ("display", json!({ "pick_display": "none" }), vec![(Val, "pick_display")]),
        // channel_prefs
        ("channel_prefs", json!({ "channels": { "TW.NACB..BHZ": { "spectro_window_s": 4 } } }), vec![]),
        ("channel_prefs", json!({ "channels": { "TW.NACB..BHZ": { "spectro_db": null } } }), vec![]),
        ("channel_prefs", json!({ "channels": [] }), vec![(Val, "channels")]),
        ("channel_prefs", json!({ "channels": { "bad": {} } }), vec![(Val, "channels[\"bad\"]")]),
        ("channel_prefs", json!({ "channels": { "TW.NACB..BHZ": "x" } }), vec![(Val, "channels[\"TW.NACB..BHZ\"]")]),
        ("channel_prefs", json!({ "channels": { "TW.NACB..BHZ": { "spectro_window_s": 100 } } }), vec![(Val, "channels[\"TW.NACB..BHZ\"].spectro_window_s")]),
        ("channel_prefs", json!({ "channels": { "TW.NACB..BHZ": { "spectro_db": { "min": 10, "max": 0 } } } }), vec![(Val, "channels[\"TW.NACB..BHZ\"].spectro_db")]),
        ("channel_prefs", json!({ "channels": { "TW.NACB..BHZ": {}, "tw.nacb.--.bhz": {} } }), vec![(Dup, "channels[\"tw.nacb.--.bhz\"]")]),
        // map
        ("map", json!({ "base": "streets", "show_labels": false }), vec![]),
        ("map", json!({ "base": "satellite" }), vec![(Val, "base")]),
        ("map", json!({ "show_labels": 0 }), vec![(Val, "show_labels")]),
        // app-validated: only the size
        ("keybindings", json!({ "overrides": { "wave.zoom_in": { "key": "=" }, "nope": 5 } }), vec![]),
        ("keybindings", json!({ "overrides": 5 }), vec![]),
        ("workspace", json!({ "rows": "anything", "top": { "dead": true } }), vec![]),
        // window
        ("window", json!({ "windows": { "main": { "x": -20, "y": 0, "width": 800, "height": 600 } } }), vec![]),
        ("window", json!({ "windows": { "main": { "x": 0, "y": 0, "width": 0, "height": 600 } } }), vec![(Val, "windows[\"main\"].width")]),
        ("window", json!({ "windows": { "main": { "x": "a", "y": 0, "width": 1, "height": 1, "maximized": 1 } } }), vec![(Val, "windows[\"main\"].x"), (Val, "windows[\"main\"].maximized")]),
    ];
    for (section, data, want) in cases {
        // Problems come in field order; compare them as sets.
        let mut got = problems_of(section, data.clone());
        let mut want: Vec<(ProblemCode, Option<String>)> = want
            .into_iter()
            .map(|(c, p)| (c, Some(p.to_owned())))
            .collect();
        got.sort_by(|a, b| a.1.cmp(&b.1));
        want.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(got, want, "{section}: {data}");
    }
    // Section data is always an object.
    for c in codecs() {
        assert_eq!(
            problems_of(c.name(), json!([1])),
            [(Sec, None)],
            "{}",
            c.name()
        );
    }
    // App sections refuse more than 1 MiB.
    let big = json!({ "rows": "x".repeat(config::APP_SECTION_MAX_BYTES) });
    assert_eq!(problems_of("workspace", big.clone()), [(Val, None)]);
    assert_eq!(
        problems_of("keybindings", json!({ "overrides": big })),
        [(Val, None)]
    );
}

#[test]
fn problem_messages_name_the_rule() {
    let err = codec("sources")
        .validate(
            &json!({ "sources": [{ "id": "a", "name": "A", "endpoint": "h:1", "poll_secs": 0 }] }),
        )
        .expect_err("poll 0");
    assert_eq!(err[0].message, "must be between 1 and 3600, got 0");
    assert_eq!(err[0].path.as_deref(), Some("sources[0].poll_secs"));
    let err = codec("monitor")
        .validate(&json!({ "step_s": 0 }))
        .expect_err("step 0");
    assert_eq!(err[0].message, "step_s 0 must be between 1 and 600");
    let err = codec("locate")
        .validate(&json!({ "model": "iasp91" }))
        .expect_err("model");
    assert!(err[0].message.contains("tw_ps_h14"), "{}", err[0].message);
}

// ---------------------------------------------------------- normalisation

/// Overwrite one section from an archive, then read the stored data.
fn import_one(cs: &ConfigStore, section: &str, data: Value, mode: ImportMode) -> Value {
    let a = archive(json!({ section: env(data) }));
    apply(cs.store(), &codecs(), &a, &plan(&[(section, mode)])).expect("apply");
    stored(cs, section)
}

#[test]
fn values_are_normalised_after_validation() {
    let cs = store();
    let subs = import_one(
        &cs,
        "subscriptions",
        json!({ "pinned": ["JP.YOJ..BHZ", " iu.tato.00.bhz ", "JP.YOJ.--.BHZ"], "unpinned": ["tw.nacb..bhe"] }),
        ImportMode::Overwrite,
    );
    assert_eq!(
        subs,
        json!({ "pinned": ["IU.TATO.00.BHZ", "JP.YOJ.--.BHZ"], "unpinned": ["TW.NACB.--.BHE"] })
    );

    let sources = import_one(
        &cs,
        "sources",
        json!({ "sources": [{
            "id": "src-a", "name": " A ", "endpoint": " a.example:18000 ", "poll_secs": 1,
            "use_seedlink": false, "use_fdsn": false, "streams": ["tw.nacb..bhz"],
        }] }),
        ImportMode::Overwrite,
    );
    let list = sources["sources"].as_array().expect("list");
    let ids: Vec<&str> = list.iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(
        ids,
        ["src-a", "earthscope-tw", "exptech-studio"],
        "built-ins added back"
    );
    let a = &list[0];
    assert_eq!(a["name"], "A");
    assert_eq!(a["endpoint"], "a.example:18000");
    // `normalize_source`: poll clamped to 3 s, no paired FDSN → SeedLink only.
    assert_eq!(a["poll_secs"], 3);
    assert_eq!(
        (a["use_seedlink"].as_bool(), a["use_fdsn"].as_bool()),
        (Some(true), Some(false))
    );
    assert_eq!(a["streams"], json!(["TW.NACB.--.BHZ"]));
    assert_eq!(a["protocol"], "seedlink");

    let prefs = import_one(
        &cs,
        "channel_prefs",
        json!({ "channels": { "tw.nacb..bhz": { "spectro_window_s": 4 }, "TW.SSLB..BHZ": {}, "TW.YULB..BHZ": { "spectro_db": null } } }),
        ImportMode::Overwrite,
    );
    assert_same(
        &prefs,
        &json!({ "channels": { "TW.NACB.--.BHZ": { "spectro_window_s": 4 } } }),
        "empty entries dropped, keys canonical",
    );

    let monitor = import_one(
        &cs,
        "monitor",
        json!({ "exclude": [" tw.eld", "TW.ELD", "IU.TATO"] }),
        ImportMode::Overwrite,
    );
    assert_eq!(monitor["exclude"], json!(["TW.ELD", "IU.TATO"]));
    assert_same(
        &monitor["step_s"],
        &json!(30),
        "missing fields take defaults",
    );

    let time = import_one(
        &cs,
        "time",
        json!({ "ntp_server": " ntp.example " }),
        ImportMode::Overwrite,
    );
    assert_eq!(time, json!({ "ntp_server": "ntp.example" }));

    let stations = import_one(
        &cs,
        "stations",
        json!({ "history_selection": ["src-a-fdsn|TW.NACB", "src-a-fdsn|TW.NACB", "earthscope-tw|TW.SSLB"] }),
        ImportMode::Overwrite,
    );
    assert_eq!(
        stations,
        json!({ "history_selection": ["src-a-fdsn|TW.NACB", "earthscope-tw|TW.SSLB"], "picker_mode": "map", "favourites": [] })
    );
}

// ----------------------------------------------------------------- merges

#[test]
fn keyed_sections_merge_and_the_file_wins() {
    let cs = store();
    upsert(&cs, custom_source("src-a")).expect("a");
    upsert(&cs, custom_source("src-b")).expect("b");
    cs.pin(&["TW.NACB..BHZ".into()]).expect("pin");
    cs.unpin(&["TW.SSLB..BHZ".into()]).expect("unpin");
    for (nslc, w) in [("TW.NACB..BHZ", 2.0), ("TW.SSLB..BHZ", 3.0)] {
        cs.apply(ConfigCommand::ChannelPrefsSet {
            nslc: nslc.into(),
            spectro_db: None,
            spectro_window_s: Some(Some(w)),
        })
        .expect("prefs");
    }
    set(
        &cs,
        "keybindings",
        json!({ "overrides": { "wave.zoom_in": { "key": "=" }, "wave.pick_p": { "key": "p" } } }),
    )
    .expect("keys");

    let mut exptech = obj(serde_json::to_value(&builtin_sources()[1]).expect("json"));
    exptech.insert("name".into(), json!("ExpTech (renamed)"));
    exptech.insert("streams".into(), json!([]));
    let a = archive(json!({
        "sources": env(json!({ "sources": [Value::Object(exptech), custom_source("src-c")] })),
        "subscriptions": env(json!({ "pinned": ["TW.SSLB..BHZ"], "unpinned": ["TW.YULB..BHZ"] })),
        "channel_prefs": env(json!({ "channels": { "TW.NACB..BHZ": { "spectro_window_s": 4 }, "TW.YULB..BHZ": { "spectro_window_s": 5 } } })),
        "keybindings": env(json!({ "overrides": { "wave.zoom_in": { "key": "+", "mod": true }, "heli.now": { "key": "n" } } })),
    }));
    let p = preview(cs.store(), &codecs(), &a).expect("preview");
    for s in &p.sections {
        assert_eq!(s.default_mode, ImportMode::Merge, "{}", s.section);
        assert!(s.importable && s.selected, "{s:?}");
    }
    let applied = apply(cs.store(), &codecs(), &a, &p.default_plan()).expect("apply");
    let counts: BTreeMap<&str, (usize, usize, usize)> = applied
        .iter()
        .map(|s| {
            (
                s.section.as_str(),
                (s.counts.added, s.counts.changed, s.counts.removed),
            )
        })
        .collect();
    assert_eq!(counts["sources"], (1, 1, 0));
    assert_eq!(counts["subscriptions"], (1, 1, 0));
    assert_eq!(counts["channel_prefs"], (1, 1, 0));
    assert_eq!(counts["keybindings"], (1, 1, 0));

    let view = cs.view().expect("view");
    assert_eq!(
        source_ids(&view),
        ["earthscope-tw", "exptech-studio", "src-a", "src-b", "src-c"]
    );
    assert_eq!(view.sources[1].name, "ExpTech (renamed)");
    // TW.SSLB moved from unpinned to pinned: the file wins.
    assert_eq!(
        view.subscriptions.pinned,
        ["TW.NACB.--.BHZ", "TW.SSLB.--.BHZ"]
    );
    assert_eq!(view.subscriptions.unpinned, ["TW.YULB.--.BHZ"]);
    let windows: Vec<(&str, Option<f64>)> = view
        .channel_prefs
        .iter()
        .map(|(k, p)| (k.as_str(), p.spectro_window_s))
        .collect();
    assert_eq!(
        windows,
        [
            ("TW.NACB.--.BHZ", Some(4.0)),
            ("TW.SSLB.--.BHZ", Some(3.0)),
            ("TW.YULB.--.BHZ", Some(5.0))
        ]
    );
    let keys: Vec<&str> = view
        .keybindings
        .overrides
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["heli.now", "wave.pick_p", "wave.zoom_in"]);
    assert_eq!(
        view.keybindings.overrides["wave.zoom_in"],
        json!({ "key": "+", "mod": true })
    );
}

#[test]
fn built_ins_survive_an_overwrite() {
    let cs = store();
    upsert(&cs, custom_source("src-a")).expect("a");
    let mut earthscope = obj(config::source_doc(&builtin_sources()[0]).expect("json"));
    earthscope.insert("enabled".into(), json!(false));
    let a = archive(json!({
        "sources": env(json!({ "sources": [custom_source("src-z"), Value::Object(earthscope)] })),
    }));
    let applied = apply(
        cs.store(),
        &codecs(),
        &a,
        &plan(&[("sources", ImportMode::Overwrite)]),
    )
    .expect("overwrite");
    // src-a removed; built-ins changed or kept, never removed.
    assert_eq!(applied[0].counts.removed, 1);
    let view = cs.view().expect("view");
    assert_eq!(
        source_ids(&view),
        ["src-z", "earthscope-tw", "exptech-studio"]
    );
    assert!(!view.sources[1].enabled, "an import may change a built-in");
}

// ------------------------------------------------------ source commands

#[test]
fn source_remove_refuses_built_ins_and_prunes_history() {
    let cs = store();
    upsert(&cs, custom_source("src-a")).expect("a");
    set(
        &cs,
        "stations",
        json!({ "history_selection": ["src-a-fdsn|TW.NACB", "earthscope-tw-fdsn|TW.SSLB", "src-a|TW.YULB"] }),
    )
    .expect("history");
    for id in ["earthscope-tw", "exptech-studio"] {
        assert!(matches!(
            cs.apply(ConfigCommand::SourceRemove { id: id.into() }),
            Err(ConfigError::BuiltinSource(_))
        ));
    }
    assert!(matches!(
        cs.apply(ConfigCommand::SourceRemove { id: "nope".into() }),
        Err(ConfigError::NoSuchSource(_))
    ));
    let view = cs
        .apply(ConfigCommand::SourceRemove { id: "src-a".into() })
        .expect("remove");
    assert_eq!(source_ids(&view), ["earthscope-tw", "exptech-studio"]);
    assert_eq!(
        view.stations.history_selection,
        ["earthscope-tw-fdsn|TW.SSLB"]
    );
}

#[test]
fn source_upsert_and_move() {
    let cs = store();
    upsert(&cs, custom_source("src-a")).expect("a");
    upsert(&cs, custom_source("src-b")).expect("b");
    let mut changed = obj(custom_source("src-a"));
    changed.insert("filter".into(), json!("YY.*.*.HHZ"));
    let view = upsert(&cs, Value::Object(changed)).expect("replace");
    assert_eq!(
        source_ids(&view),
        ["earthscope-tw", "exptech-studio", "src-a", "src-b"],
        "a replace keeps the place"
    );
    assert_eq!(view.sources[2].filter, "YY.*.*.HHZ");
    let view = cs
        .apply(ConfigCommand::SourceMove {
            id: "src-b".into(),
            before: Some("earthscope-tw".into()),
        })
        .expect("move");
    assert_eq!(
        source_ids(&view),
        ["src-b", "earthscope-tw", "exptech-studio", "src-a"]
    );
    let view = cs
        .apply(ConfigCommand::SourceMove {
            id: "src-b".into(),
            before: None,
        })
        .expect("move last");
    assert_eq!(
        source_ids(&view),
        ["earthscope-tw", "exptech-studio", "src-a", "src-b"]
    );
    let revision = view.revision;
    for bad in [
        json!({ "id": "src-c", "name": "C", "endpoint": "c:1", "poll_secs": 0 }),
        json!({ "id": "", "name": "C", "endpoint": "c:1" }),
        json!({ "id": "src-c", "name": "C", "endpoint": "" }),
        json!({ "id": "src-c", "endpoint": "c:1" }),
    ] {
        assert!(
            matches!(upsert(&cs, bad.clone()), Err(ConfigError::Invalid(_))),
            "{bad}"
        );
    }
    assert!(matches!(
        cs.apply(ConfigCommand::SourceMove {
            id: "nope".into(),
            before: None
        }),
        Err(ConfigError::NoSuchSource(_))
    ));
    assert_eq!(
        cs.view().expect("view").revision,
        revision,
        "nothing written"
    );
}

#[test]
fn needs_apply_flips_on_an_edit_and_clears_after_record_applied() {
    let cs = store();
    assert!(!cs.view().expect("view").needs_apply, "nothing applied yet");
    let view = cs
        .record_applied(&active_signature(&builtin_sources()))
        .expect("record");
    assert!(!view.needs_apply);

    let mut edited = obj(config::source_doc(&builtin_sources()[0]).expect("json"));
    edited.insert("filter".into(), json!("TW.*.*.HH?"));
    let view = upsert(&cs, Value::Object(edited)).expect("edit");
    assert!(view.needs_apply, "an enabled source's filter changed");
    let view = cs
        .record_applied(&active_signature(&view.sources))
        .expect("record");
    assert!(!view.needs_apply);

    // Name and auto_connect edits, and disabled sources, need no Apply.
    let mut renamed = obj(config::source_doc(&view.sources[1]).expect("json"));
    renamed.insert("name".into(), json!("ExpTech"));
    renamed.insert("auto_connect".into(), json!(false));
    assert!(
        !upsert(&cs, Value::Object(renamed))
            .expect("rename")
            .needs_apply
    );
    let mut disabled = obj(custom_source("src-off"));
    disabled.insert("enabled".into(), json!(false));
    assert!(
        !upsert(&cs, Value::Object(disabled))
            .expect("disabled")
            .needs_apply
    );
    let view = upsert(&cs, custom_source("src-on")).expect("enabled");
    assert!(view.needs_apply);
}

// ---------------------------------------------------------------- legacy

fn legacy(section: &str, data: Value) -> LegacySection {
    LegacySection {
        section: section.into(),
        data,
    }
}

#[test]
fn the_first_import_legacy_of_a_section_wins() {
    let cs = store();
    let report = cs
        .import_legacy(vec![
            legacy("general", json!({ "theme": "light" })),
            legacy("general", json!({ "theme": "system" })),
            legacy("monitor", json!({ "step_s": 0 })),
            legacy("window", json!({ "windows": {} })),
        ])
        .expect("import");
    assert_eq!(report.imported, ["general"]);
    assert!(report.ignored.is_empty());
    let codes: Vec<(ProblemCode, Option<&str>)> = report
        .problems
        .iter()
        .map(|p| (p.code, p.section.as_deref()))
        .collect();
    assert_eq!(
        codes,
        [
            (ProblemCode::UnknownSection, Some("window")),
            (ProblemCode::InvalidValue, Some("monitor")),
        ]
    );
    assert_eq!(report.view.general.theme, Theme::Light);
    assert!(!report.view.legacy_pending.contains(&"general".to_owned()));
    assert!(
        report.view.legacy_pending.contains(&"monitor".to_owned()),
        "a refused section stays pending"
    );

    // Later imports of an imported section are ignored, from any window.
    let report = cs
        .apply(ConfigCommand::ImportLegacy {
            sections: vec![
                legacy("general", json!({ "theme": "system" })),
                legacy("monitor", json!({ "step_s": 45 })),
            ],
        })
        .expect("second import");
    assert_eq!(report.general.theme, Theme::Light);
    assert!((report.monitor.step_s - 45.0).abs() < 1e-12);
    let again = cs
        .import_legacy(vec![legacy("monitor", json!({ "step_s": 60 }))])
        .expect("third");
    assert_eq!(again.ignored, ["monitor"]);
    assert!((again.view.monitor.step_s - 45.0).abs() < 1e-12);
}

#[test]
fn every_legacy_key_is_in_the_all_keys_fixture() {
    let storage = legacy_storage("all-keys.json");
    let keys: Vec<&str> = storage.keys().map(String::as_str).collect();
    let mut want = legacy::KEYS.to_vec();
    want.sort_unstable();
    assert_eq!(keys, want);
    for k in [
        "qn.monitor.v1",
        "qn.monitor.v2",
        "qn.monitor.v3",
        "qn.monitor.v4",
    ] {
        assert!(storage.contains_key(k), "{k}");
    }
}

fn import_fixture(name: &str) -> (ConfigStore, config::LegacyReport) {
    let cs = store();
    let sections = legacy::sections_from_local_storage(&legacy_storage(name));
    let names: Vec<&str> = sections.iter().map(|s| s.section.as_str()).collect();
    assert_eq!(
        names,
        config::LEGACY_SECTIONS,
        "{name}: every legacy section"
    );
    let report = cs.import_legacy(sections).expect("import");
    assert_eq!(report.imported, config::LEGACY_SECTIONS, "{name}");
    assert!(report.view.legacy_pending.is_empty(), "{name}");
    (cs, report)
}

#[test]
fn the_all_keys_fixture_imports_into_every_section() {
    let (cs, report) = import_fixture("all-keys.json");
    // The one history key whose source was removed earlier is dropped.
    let warnings: Vec<(ProblemCode, Option<&str>)> = report
        .problems
        .iter()
        .map(|p| (p.code, p.section.as_deref()))
        .collect();
    assert_eq!(
        warnings,
        [(ProblemCode::DroppedReference, Some("stations"))]
    );
    assert!(report.problems[0].message.contains("src-removed-4-fdsn"));

    let v = cs.view_with(true).expect("view");
    assert_same(
        &serde_json::to_value(&v.general).expect("json"),
        &json!({ "locale": "ja", "timezone": "utc", "theme": "light", "run_in_background": false, "hardware_acceleration": true }),
        "general",
    );
    assert_eq!(v.time.ntp_server.as_deref(), Some("time.google.com"));
    // `qn.sources.v1` is the P2 golden value: already normalised.
    let golden = qn_engine::sources::sources_from_json(Some(
        legacy_storage("all-keys.json")["qn.sources.v1"].as_str(),
    ));
    assert_eq!(v.sources, golden);
    assert_eq!(v.sources.len(), 5);
    assert_eq!(
        v.subscriptions.pinned,
        [
            "IU.TATO.00.BH1",
            "IU.TATO.00.BH2",
            "IU.TATO.00.BHZ",
            "JP.YOJ.--.BHE",
            "JP.YOJ.--.BHN",
            "JP.YOJ.--.BHZ"
        ]
    );
    assert!(v.subscriptions.unpinned.is_empty());
    assert_eq!(
        v.stations.history_selection,
        [
            "earthscope-tw-fdsn|TW.NACB",
            "earthscope-tw-fdsn|TW.SSLB",
            "src-geofon-gfz-2kq-1-fdsn|GE.APE",
            "src-geonet-nz-fdsn-5yd-2|NZ.WEL"
        ]
    );
    assert_eq!(enum_text(&v.stations.picker_mode), "list");
    // v4 wins over the older keys left behind.
    assert_eq!(
        v.monitor,
        MonitorSettings {
            step_s: 30.0,
            window_s: 600.0,
            notify_magnitude: 3.5,
            sound: true,
            popup: false,
            autostart: true,
            exclude: vec!["TW.ELD".into(), "TW.WFSB".into()],
        }
    );
    assert_same(
        &serde_json::to_value(&v.locate).expect("json"),
        &json!({ "method": "phasenet", "model": "tw_ps_h14", "station_terms": true }),
        "locate",
    );
    assert_same(
        &serde_json::to_value(&v.display).expect("json"),
        &json!({ "pick_display": "current", "row_height_px": 120, "startup_span_s": 900,
                 "spectro_palette": "viridis", "spectro_db": { "mode": "manual", "min": -20, "max": 80 },
                 "spectro_window_s": 2 }),
        "display",
    );
    assert_same(
        &serde_json::to_value(&v.channel_prefs).expect("json"),
        &json!({ "TW.NACB.--.BHZ": { "spectro_window_s": 10 },
                 "TW.SSLB.--.BHZ": { "spectro_db": { "mode": "manual", "min": -10, "max": 60 }, "spectro_window_s": 4 } }),
        "channel_prefs",
    );
    assert_same(
        &serde_json::to_value(&v.map).expect("json"),
        &json!({ "base": "terrain", "show_catalog": true, "show_labels": false, "show_circles": true }),
        "map",
    );
    assert_eq!(
        serde_json::to_value(&v.keybindings).expect("json"),
        json!({ "overrides": {
            "global.save": { "key": "s", "mod": true, "shift": true },
            "wave.pick_p": { "key": "q" },
            "wave.zoom_in": { "key": "=", "mod": true },
        } })
    );
    let ws = v.workspace.expect("workspace");
    let mut keys: Vec<&str> = ws
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "auto_seen",
            "event_panel",
            "filter",
            "heli",
            "last_filter",
            "left",
            "live_span_s",
            "rows"
        ],
        "the layout slices in snake_case, without `top`"
    );
    assert_eq!(ws["live_span_s"], 900);
    assert_eq!(ws["rows"].as_array().map(Vec::len), Some(5));
    assert_eq!(ws["auto_seen"]["20261214031207.42"], 3);
}

fn monitor_of(name: &str) -> MonitorSettings {
    import_fixture(name).1.view.monitor
}

#[test]
fn older_monitor_keys_move_old_defaults_to_new_ones() {
    // v3 wins over v2 and v1; it had no `popup`.
    assert_eq!(
        monitor_of("monitor-v3.json"),
        MonitorSettings {
            step_s: 20.0,
            window_s: 600.0,
            notify_magnitude: 3.0,
            sound: true,
            popup: true,
            autostart: true,
            exclude: vec!["TW.ELD".into()],
        }
    );
    // v2: step 15 → 30, its default window 3600 → 300, autostart on.
    assert_eq!(
        monitor_of("monitor-v2.json"),
        MonitorSettings {
            step_s: 30.0,
            window_s: 300.0,
            notify_magnitude: 4.0,
            sound: false,
            popup: true,
            autostart: true,
            exclude: Vec::new(),
        }
    );
    // v1: step 15 → 30, window 240 → 300, autostart on.
    assert_eq!(
        monitor_of("monitor-v1.json"),
        MonitorSettings {
            step_s: 30.0,
            window_s: 300.0,
            notify_magnitude: 4.0,
            sound: true,
            popup: true,
            autostart: true,
            exclude: Vec::new(),
        }
    );
    // The 3600 s rule is v2's only; v4 is read as it is.
    let one = |k: &str, v: &str| BTreeMap::from([(k.to_owned(), v.to_owned())]);
    let m = legacy::monitor(&one("qn.monitor.v1", r#"{"step_s":20,"window_s":3600}"#)).0;
    assert_eq!((m.step_s, m.window_s), (20.0, 3600.0));
    let m = legacy::monitor(&one(
        "qn.monitor.v4",
        r#"{"step_s":15,"window_s":240,"autostart":false}"#,
    ))
    .0;
    assert_eq!((m.step_s, m.window_s, m.autostart), (15.0, 240.0, false));
    // The window must hold two cycles; otherwise it falls back.
    let m = legacy::monitor(&one("qn.monitor.v4", r#"{"step_s":120,"window_s":200}"#)).0;
    assert_eq!((m.step_s, m.window_s), (120.0, 300.0));
    let m = legacy::monitor(&one("qn.monitor.v4", r#"{"step_s":200,"window_s":"x"}"#)).0;
    assert_eq!(m.window_s, 400.0);
    let m = legacy::monitor(&one("qn.monitor.v4", r#"{"notify_magnitude":3.14}"#)).0;
    assert!((m.notify_magnitude - 3.1).abs() < 1e-12);
}

#[test]
fn broken_legacy_values_fall_back_field_by_field() {
    let (cs, report) = import_fixture("invalid-values.json");
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    let v = cs.view_with(true).expect("view");
    let d = default_sections();
    let json_of = |x: &dyn erased::Json| x.json();
    assert_same(&json_of(&v.general), &d["general"], "general");
    assert_same(&json_of(&v.time), &d["time"], "time");
    assert_eq!(v.sources, builtin_sources());
    assert_same(
        &json_of(&v.subscriptions),
        &d["subscriptions"],
        "subscriptions",
    );
    assert_eq!(v.stations.history_selection, ["earthscope-tw-fdsn|TW.NACB"]);
    assert_eq!(enum_text(&v.stations.picker_mode), "map");
    assert_eq!(v.monitor, MonitorSettings::default());
    assert_same(&json_of(&v.locate), &d["locate"], "locate");
    // Clamped like the page does, then to the engine's one-day limit; a
    // broken dB range keeps its mode and takes the default bounds.
    assert_same(
        &json_of(&v.display),
        &json!({ "pick_display": "all", "row_height_px": 360, "startup_span_s": 86400,
                 "spectro_palette": "inferno", "spectro_db": { "mode": "manual", "min": 0, "max": 100 },
                 "spectro_window_s": 5 }),
        "display",
    );
    assert!(v.channel_prefs.is_empty());
    assert_same(&json_of(&v.map), &d["map"], "map");
    assert!(v.keybindings.overrides.is_empty());
    // App-validated: copied for the app to repair.
    assert_eq!(v.workspace, Some(json!({ "rows": "none" })));
}

#[test]
fn an_empty_local_storage_imports_the_defaults() {
    let (cs, _) = import_fixture("empty.json");
    let fresh = store().view_with(true).expect("fresh");
    let mut v = cs.view_with(true).expect("view");
    v.revision = fresh.revision;
    v.section_revisions = fresh.section_revisions.clone();
    v.legacy_pending = fresh.legacy_pending.clone();
    assert_eq!(v, fresh);
}

/// `serde_json::to_value` for the view's typed parts.
mod erased {
    pub trait Json {
        fn json(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> serde_json::Value {
            serde_json::to_value(self).expect("json")
        }
    }
}

fn enum_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

// ------------------------------------------------------------------- set

#[test]
fn set_refuses_the_sections_that_have_their_own_writers() {
    let cs = store();
    for section in [
        "sources",
        "subscriptions",
        "monitor",
        "channel_prefs",
        "window",
        "responses",
    ] {
        assert!(
            matches!(
                set(&cs, section, json!({})),
                Err(ConfigError::NotSettable { .. })
            ),
            "{section}"
        );
    }
    assert!(matches!(
        set(&cs, "telemetry", json!({})),
        Err(ConfigError::UnknownSection(_))
    ));
    assert_eq!(cs.view().expect("view").revision, 0);

    // A shallow patch keeps the other fields and unknown stored ones.
    cs.store()
        .write(|tx| tx.put_section("general", 1, &json!({ "theme": "light", "added_later": 7 })))
        .expect("seed");
    let view = set(&cs, "general", json!({ "locale": "en" })).expect("set");
    assert_eq!(view.general.theme, Theme::Light);
    assert_eq!(stored(&cs, "general")["added_later"], 7);
    assert_eq!(stored(&cs, "general")["locale"], "en");
    // An invalid patch changes nothing.
    let revision = view.revision;
    let Err(ConfigError::Invalid(problems)) = set(&cs, "general", json!({ "theme": "blue" }))
    else {
        panic!("an invalid theme must be refused");
    };
    assert_eq!(problems[0].path.as_deref(), Some("theme"));
    assert_eq!(cs.view().expect("view").revision, revision);
    // `set` on stations prunes keys whose source does not exist.
    let view = set(
        &cs,
        "stations",
        json!({ "history_selection": ["nope-fdsn|TW.NACB", "exptech-studio-fdsn|TW.NACB"] }),
    )
    .expect("stations");
    assert_eq!(
        view.stations.history_selection,
        ["exptech-studio-fdsn|TW.NACB"]
    );
    // The workspace is only in the view on request.
    set(&cs, "workspace", json!({ "live_span_s": 120 })).expect("workspace");
    assert!(cs.view().expect("view").workspace.is_none());
    let with = cs
        .apply(ConfigCommand::Get {
            include: vec![config::ViewPart::Workspace],
        })
        .expect("get");
    let ws = with.workspace.expect("workspace");
    assert_eq!(ws["live_span_s"], 120);
    assert!(
        ws["rows"].is_array(),
        "the default workspace is the base of a patch"
    );
}

#[test]
fn monitor_settings_are_stored_through_their_own_writer() {
    let cs = store();
    let s = MonitorSettings {
        step_s: 45.0,
        exclude: vec!["tw.eld".into()],
        ..MonitorSettings::default()
    };
    let view = cs.set_monitor(s).expect("store");
    assert_eq!(view.monitor.step_s, 45.0);
    assert_eq!(view.monitor.exclude, ["TW.ELD"]);
    let bad = MonitorSettings {
        window_s: 10.0,
        ..MonitorSettings::default()
    };
    assert!(matches!(cs.set_monitor(bad), Err(ConfigError::Invalid(_))));
}

#[test]
fn pin_and_unpin_keep_one_state_per_channel() {
    let cs = store();
    let view = cs
        .pin(&["JP.YOJ..BHZ".into(), "tw.nacb.--.bhe".into()])
        .expect("pin");
    assert_eq!(
        view.subscriptions.pinned,
        ["JP.YOJ.--.BHZ", "TW.NACB.--.BHE"]
    );
    let view = cs.unpin(&["JP.YOJ.--.BHZ".into()]).expect("unpin");
    assert_eq!(view.subscriptions.pinned, ["TW.NACB.--.BHE"]);
    assert_eq!(view.subscriptions.unpinned, ["JP.YOJ.--.BHZ"]);
    let view = cs.pin(&["JP.YOJ..BHZ".into()]).expect("pin again");
    assert!(view.subscriptions.unpinned.is_empty());
    assert!(matches!(
        cs.pin(&["TW.NACB".into()]),
        Err(ConfigError::Invalid(_))
    ));
}

#[test]
fn channel_prefs_set_sets_and_clears_one_override() {
    let cs = store();
    let cmd = |text: &str| -> ConfigCommand { serde_json::from_str(text).expect(text) };
    cs.apply(cmd(
        r#"{"type":"channel_prefs_set","nslc":"TW.NACB..BHZ","spectro_db":{"mode":"manual","min":-20,"max":30},"spectro_window_s":4}"#,
    ))
    .expect("set both");
    // A missing field is left alone; null clears.
    let view = cs
        .apply(cmd(
            r#"{"type":"channel_prefs_set","nslc":"tw.nacb.--.bhz","spectro_db":null}"#,
        ))
        .expect("clear dB");
    let entry = &view.channel_prefs["TW.NACB.--.BHZ"];
    assert_eq!(entry.spectro_db, None);
    assert_eq!(entry.spectro_window_s, Some(4.0));
    let view = cs
        .apply(cmd(
            r#"{"type":"channel_prefs_set","nslc":"TW.NACB..BHZ","spectro_window_s":null}"#,
        ))
        .expect("clear window");
    assert!(view.channel_prefs.is_empty(), "an empty entry is dropped");
    let bad = cs.apply(ConfigCommand::ChannelPrefsSet {
        nslc: "TW.NACB..BHZ".into(),
        spectro_db: Some(Some(SpectroDb {
            mode: SpectroDbMode::Manual,
            min: 10.0,
            max: 0.0,
        })),
        spectro_window_s: None,
    });
    assert!(matches!(bad, Err(ConfigError::Invalid(_))));
}

#[test]
fn commands_read_the_documented_json() {
    for text in [
        r#"{"type":"get"}"#,
        r#"{"type":"get","include":["workspace"]}"#,
        r#"{"type":"import_legacy","sections":[{"section":"time","data":{"ntp_server":null}}]}"#,
        r#"{"type":"set","section":"general","patch":{"theme":"dark"}}"#,
        r#"{"type":"channel_prefs_set","nslc":"TW.NACB..BHZ","spectro_window_s":2}"#,
        r#"{"type":"source_upsert","source":{"id":"a","name":"A","endpoint":"a:1"}}"#,
        r#"{"type":"source_remove","id":"a"}"#,
        r#"{"type":"source_move","id":"a","before":null}"#,
        r#"{"type":"sources_apply"}"#,
        r#"{"type":"source_connect","id":"a"}"#,
        r#"{"type":"source_disconnect","id":"a"}"#,
        r#"{"type":"sources_connect_all"}"#,
        r#"{"type":"sources_disconnect_all"}"#,
        r#"{"type":"source_refresh_fdsn","id":"a"}"#,
        r#"{"type":"clear_caches"}"#,
    ] {
        let cmd: ConfigCommand = serde_json::from_str(text).expect(text);
        let back: ConfigCommand =
            serde_json::from_value(serde_json::to_value(&cmd).expect("json")).expect("round trip");
        assert_eq!(back, cmd, "{text}");
    }
    let cs = store();
    for runtime in [
        ConfigCommand::SourcesApply,
        ConfigCommand::SourceConnect { id: "a".into() },
        ConfigCommand::SourcesDisconnectAll,
    ] {
        assert!(matches!(cs.apply(runtime), Err(ConfigError::Runtime(_))));
    }
    assert_eq!(
        cs.apply(ConfigCommand::ClearCaches)
            .expect("clear")
            .revision,
        1
    );
}

// ---------------------------------------------------- read-only sections

#[test]
fn a_section_from_a_newer_build_is_read_only() {
    let cs = store();
    cs.store()
        .write(|tx| tx.put_section("display", 2, &json!({ "pick_display": "gpu" })))
        .expect("seed");
    let view = cs.view().expect("view");
    assert_eq!(view.read_only_sections, ["display"]);
    assert_same(
        &serde_json::to_value(&view.display).expect("json"),
        &default_sections()["display"],
        "defaults in memory",
    );
    assert!(matches!(
        set(&cs, "display", json!({ "pick_display": "all" })),
        Err(ConfigError::Store(_))
    ));
    assert_eq!(
        stored(&cs, "display"),
        json!({ "pick_display": "gpu" }),
        "kept untouched"
    );
    let a = archive(json!({ "display": env(json!({ "pick_display": "all" })) }));
    let p = preview(cs.store(), &codecs(), &a).expect("preview");
    assert!(!p.sections[0].importable);
    assert_eq!(p.sections[0].problems[0].code, ProblemCode::NewerSchema);
    assert!(
        export(
            cs.store(),
            &codecs(),
            Some(&["display"]),
            &ArchiveOptions::new("t", 0)
        )
        .is_err()
    );
}

// ----------------------------------------------------- preview warnings

#[test]
fn previews_warn_about_restarts_and_dropped_history_keys() {
    let cs = store();
    set(
        &cs,
        "stations",
        json!({ "history_selection": ["exptech-studio-fdsn|TW.NACB"] }),
    )
    .expect("history");
    let a = archive(json!({
        "general": env(json!({ "hardware_acceleration": false })),
        "window": env(json!({ "windows": { "main": { "x": 0, "y": 0, "width": 800, "height": 600 } } })),
        "stations": env(json!({ "history_selection": ["earthscope-tw|TW.NACB", "gone-fdsn|TW.SSLB"] })),
        "sources": env(json!({ "sources": [custom_source("src-a")] })),
    }));
    let p = preview(cs.store(), &codecs(), &a).expect("preview");
    let warnings = |name: &str| -> Vec<ProblemCode> {
        let s = p.sections.iter().find(|s| s.section == name).expect(name);
        assert!(s.importable, "{name}: warnings do not block");
        s.problems.iter().map(|p| p.code).collect()
    };
    assert_eq!(warnings("general"), [ProblemCode::AppliesOnRestart]);
    assert_eq!(warnings("window"), [ProblemCode::AppliesOnRestart]);
    assert_eq!(warnings("stations"), [ProblemCode::DroppedReference]);
    // Merging sources removes nothing, so no history key is lost.
    assert!(warnings("sources").is_empty());

    // Overwriting sources keeps the built-ins, so their history keys stay;
    // the file's key of a missing source is dropped.
    let applied = apply(
        cs.store(),
        &codecs(),
        &a,
        &plan(&[
            ("sources", ImportMode::Overwrite),
            ("stations", ImportMode::Overwrite),
        ]),
    )
    .expect("apply");
    assert_eq!(applied.len(), 2);
    assert_eq!(
        cs.view().expect("view").stations.history_selection,
        ["earthscope-tw|TW.NACB"]
    );
}

// ------------------------------------------------------- export / import

#[test]
fn export_removes_url_userinfo_and_names_the_sources() {
    let cs = store();
    upsert(
        &cs,
        json!({ "id": "src-private", "name": "Private FDSN", "protocol": "fdsn",
                "endpoint": "https://user:secret@fdsn.example/" }),
    )
    .expect("upsert");
    let view = cs.view().expect("view");
    assert_eq!(redacted_source_ids(&view.sources), ["src-private"]);
    let out = export(
        cs.store(),
        &codecs(),
        Some(&["sources"]),
        &ArchiveOptions::new("t", 0),
    )
    .expect("export");
    let a = read_archive(&out.bytes).expect("read");
    let list = a.section("sources").expect("sources").data["sources"].clone();
    let private = list
        .as_array()
        .expect("list")
        .iter()
        .find(|s| s["id"] == "src-private")
        .expect("exported")
        .clone();
    assert_eq!(private["endpoint"], "https://fdsn.example/");
    let text = String::from_utf8_lossy(&out.bytes).to_string();
    assert!(!text.contains("secret"));
    // The store keeps what the user typed.
    assert_eq!(
        cs.view().expect("view").sources[2].endpoint,
        "https://user:secret@fdsn.example/"
    );
}

#[test]
fn the_settings_v1_all_fixture_round_trips() {
    let file = read_archive(&fixture("settings-v1-all.json.gz")).expect("fixture reads");
    assert!(file.compressed);
    let known: Vec<&str> = codecs().iter().map(|c| c.name()).collect();
    let cs = store();
    let p = preview(cs.store(), &codecs(), &file).expect("preview");
    for s in &p.sections {
        if s.section == "responses" {
            // Until the responses codec exists (P15).
            assert!(!s.known);
            assert_eq!(s.problems[0].code, ProblemCode::UnknownSection);
        } else {
            assert!(s.known && s.importable, "{s:?}");
        }
    }
    assert_eq!(
        p.sections.len(),
        known.len() + 1,
        "every section plus responses"
    );
    let all: ImportPlan = known
        .iter()
        .map(|n| ((*n).to_owned(), ImportMode::Overwrite))
        .collect();
    apply(cs.store(), &codecs(), &file, &all).expect("apply");

    // Export writes back exactly the file's data.
    let out = export(
        cs.store(),
        &codecs(),
        Some(&known),
        &ArchiveOptions::new("26.1.0-26w50a", 1_797_302_172),
    )
    .expect("export");
    let back = read_archive(&out.bytes).expect("own export");
    for name in &known {
        assert_same(
            &back.section(name).expect(name).data,
            &file.section(name).expect(name).data,
            name,
        );
    }
    assert_eq!(back.created, file.created);

    // Export, then overwrite every section: the store is unchanged except
    // `revision` and `updated_at` (format 7.4).
    let rows = |cs: &ConfigStore| -> Vec<(u32, Value)> {
        known
            .iter()
            .map(|n| {
                let row = cs.store().section(n).expect("read").expect("row");
                (row.schema, row.data)
            })
            .collect()
    };
    let before = rows(&cs);
    let revision = cs.view().expect("view").revision;
    let applied = apply(cs.store(), &codecs(), &back, &all).expect("re-import");
    assert!(applied.iter().all(|s| s.counts.is_noop()), "{applied:?}");
    assert_eq!(rows(&cs), before);
    assert_eq!(cs.view().expect("view").revision, revision + 1);

    // A failing section rolls the whole apply back.
    let mut sections = Map::new();
    for s in &back.sections {
        let mut data = s.data.clone();
        match s.name.as_str() {
            "general" => data["theme"] = json!("system"),
            "monitor" => data["step_s"] = json!(0),
            _ => {}
        }
        sections.insert(s.name.clone(), json!({ "schema": s.schema, "data": data }));
    }
    let broken = archive(Value::Object(sections));
    let err = apply(cs.store(), &codecs(), &broken, &all).expect_err("monitor is invalid");
    assert!(matches!(err, ApplyError::Problems(_)), "{err:?}");
    assert_eq!(cs.view().expect("view").revision, revision + 1);
    assert_eq!(rows(&cs), before);
}

// ------------------------------------------------- shell sections (P17)

fn bounds(x: i32, y: i32, width: u32, height: u32, maximized: bool) -> config::WindowBounds {
    config::WindowBounds {
        x,
        y,
        width,
        height,
        maximized,
    }
}

/// `window` (format 4.13) is written by the desktop shell alone: one label
/// at a time, keeping the others, and nothing at all when the geometry did
/// not change. Each write is one `StoreChange` naming the section, which
/// the view leaves out.
#[test]
fn save_windows_keeps_other_labels_and_skips_unchanged_writes() {
    let cs = store();
    let changes = cs.subscribe();
    assert!(cs.window().expect("window").windows.is_empty());

    let main = BTreeMap::from([("main".to_owned(), bounds(10, 20, 1200, 800, false))]);
    assert!(cs.save_windows(&main).expect("save"));
    let change = changes.try_recv().expect("change");
    assert_eq!(change.sections, ["window"]);
    assert_eq!(cs.window().expect("window").windows, main);

    // The same geometry again: no write, no new revision.
    let revision = cs.view().expect("view").revision;
    assert!(!cs.save_windows(&main).expect("save"));
    assert!(changes.try_recv().is_err());
    assert_eq!(cs.view().expect("view").revision, revision);

    // Another label, then a new geometry for `main`: both labels are kept.
    let other = BTreeMap::from([("manual-1".to_owned(), bounds(-900, 0, 800, 600, false))]);
    assert!(cs.save_windows(&other).expect("save"));
    let moved = BTreeMap::from([("main".to_owned(), bounds(10, 20, 1200, 800, true))]);
    assert!(cs.save_windows(&moved).expect("save"));
    let stored = cs.window().expect("window").windows;
    assert_eq!(stored.len(), 2);
    assert!(stored["main"].maximized);
    assert_eq!(stored["manual-1"], other["manual-1"]);

    // `set` still refuses the section: the shell is its only writer.
    let refused = cs.apply(ConfigCommand::Set {
        section: "window".into(),
        patch: Map::new(),
    });
    assert!(matches!(refused, Err(ConfigError::NotSettable { .. })));
}

/// `general()` reads the section alone; a `set{general}` is seen there at
/// once.
#[test]
fn general_reads_the_stored_section() {
    let cs = store();
    let defaults = cs.general().expect("general");
    assert!(defaults.run_in_background && defaults.hardware_acceleration);
    set(
        &cs,
        "general",
        json!({ "run_in_background": false, "hardware_acceleration": false }),
    )
    .expect("set");
    let g = cs.general().expect("general");
    assert!(!g.run_in_background && !g.hardware_acceleration);
    assert_eq!(cs.view().expect("view").general, g);
}

/// The one-time import of an old shell file writes the section and
/// `meta.migrated.<file>` in one write, once; a refused value writes
/// neither, so the next start tries again.
#[test]
fn import_file_writes_the_section_and_the_marker_once() {
    let cs = store();
    let changes = cs.subscribe();
    let imported = cs
        .import_file::<config::GeneralSettings>(
            "app-prefs.json",
            "hardware_acceleration=false",
            |g| {
                g.hardware_acceleration = false;
            },
        )
        .expect("import");
    assert!(imported);
    let change = changes.try_recv().expect("one write");
    assert_eq!(change.sections, ["general"]);
    assert!(changes.try_recv().is_err());
    assert!(!cs.general().expect("general").hardware_acceleration);
    assert_eq!(
        cs.store()
            .migrated("app-prefs.json")
            .expect("meta")
            .as_deref(),
        Some("hardware_acceleration=false")
    );

    // A second import changes nothing and writes nothing.
    let revision = cs.view().expect("view").revision;
    let again = cs
        .import_file::<config::GeneralSettings>("app-prefs.json", "again", |g| {
            g.hardware_acceleration = true;
        })
        .expect("import");
    assert!(!again);
    assert!(!cs.general().expect("general").hardware_acceleration);
    assert_eq!(cs.view().expect("view").revision, revision);

    // A section from a newer build refuses the import: nothing is written,
    // the marker included.
    cs.store()
        .write(|tx| tx.put_section("window", 99, &json!({ "windows": {} })))
        .expect("newer window");
    let refused = cs.import_file::<config::WindowSettings>("window-state.json", "1 window", |w| {
        w.windows
            .insert("main".into(), bounds(0, 0, 800, 600, false));
    });
    assert!(refused.is_err());
    assert_eq!(
        cs.store().migrated("window-state.json").expect("meta"),
        None
    );
}

/// Since P17 the shell writes `general.hardware_acceleration` before the
/// page imports `general` (the old `app-prefs.json`, the Settings toggle):
/// that stored value wins over the page's `localStorage` copy, and every
/// other field comes from the page (docs/STATE.md 3.4).
#[test]
fn legacy_general_keeps_the_hardware_acceleration_the_shell_stored() {
    let cs = store();
    cs.import_file::<config::GeneralSettings>("app-prefs.json", "off", |g| {
        g.hardware_acceleration = false;
    })
    .expect("import");
    let report = cs
        .import_legacy(vec![LegacySection {
            section: "general".into(),
            data: json!({ "locale": "ja", "theme": "light", "run_in_background": false,
                          "hardware_acceleration": true }),
        }])
        .expect("legacy");
    assert_eq!(report.imported, ["general"]);
    let g = cs.general().expect("general");
    assert!(!g.hardware_acceleration, "the shell's value is kept");
    assert!(!g.run_in_background, "the page's value");
    assert_eq!(enum_text(&g.locale), "ja");
    assert_eq!(g.theme, Theme::Light);

    // With nothing stored before, the page's value is taken.
    let fresh = store();
    fresh
        .import_legacy(vec![LegacySection {
            section: "general".into(),
            data: json!({ "hardware_acceleration": false }),
        }])
        .expect("legacy");
    assert!(!fresh.general().expect("general").hardware_acceleration);
}
