//! The settings sections and `ConfigStore` (docs/SETTINGS_FORMAT.md section 4,
//! docs/STATE.md, "Settings sections"): the rules of every section, normalisation, the keyed
//! merges, built-ins, history pruning, `needs_apply`, `set`,
//! the fixtures and the archive round trip with the real codecs. Everything
//! runs on in-memory stores; nothing touches the network.

use std::collections::BTreeMap;

use qn_engine::MonitorSettings;
use qn_engine::backup::SectionSummary;
use qn_engine::config::{
    self, ConfigCommand, ConfigError, ConfigStore, ConfigView, Density, MONITOR_MAGNITUDE_RANGE,
    MONITOR_STEP_RANGE, MONITOR_WINDOW_RANGE, SpectroDb, SpectroDbMode, Theme, codecs,
    default_sections, redacted_source_ids,
};
use qn_engine::sources::{active_signature, builtin_sources};
use qn_store::{
    ARCHIVE_FORMAT, ApplyError, Archive, ArchiveOptions, ImportMode, ImportPlan, ProblemCode,
    SectionCodec, SectionDiff, Store, StoreError, StoreOptions, apply, export, preview,
    read_archive,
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

fn store() -> ConfigStore {
    ConfigStore::new(Store::in_memory().expect("in-memory store"))
}

fn codec(name: &str) -> &'static dyn SectionCodec<SectionSummary> {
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
        base_revision: None,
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

/// The page's velocity-model menu comes from the engine: every model of the
/// travel-time catalogue, in manifest order, with its name, scope, region,
/// kind, whether a locate can be asked for it and whether it has station
/// terms.
#[test]
fn the_view_lists_the_travel_time_catalogue() {
    let view = store().view().expect("view");
    let models = &view.velocity_models;
    assert_eq!(models, &config::velocity_models());
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    let bundled: Vec<&str> = qn_velocity::BundledModel::all().map(|b| b.id()).collect();
    assert_eq!(ids, bundled);
    let locatable: Vec<&str> = models
        .iter()
        .filter(|m| m.locatable)
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(locatable, config::model_ids());
    let mut regions: Vec<&str> = models.iter().map(|m| m.region.as_str()).collect();
    regions.dedup();
    assert_eq!(
        regions,
        [
            "global", "taiwan", "japan", "usa", "italy", "india", "generic"
        ]
    );
    let model = |id: &str| {
        models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    let jma = model("jma2001");
    assert_eq!(
        (jma.name.as_str(), jma.scope.as_str(), jma.region.as_str()),
        ("JMA2001", "regional", "japan")
    );
    assert_eq!(jma.kind, "table");
    assert!(jma.locatable && !jma.station_terms);
    let ak135 = model("ak135");
    assert_eq!(
        (ak135.scope.as_str(), ak135.region.as_str()),
        ("global", "global")
    );
    assert!(!ak135.locatable);
    let tw3d = model("tw_ps_h14");
    assert_eq!(
        (tw3d.kind.as_str(), tw3d.region.as_str()),
        ("grid3d", "taiwan")
    );
    assert!(tw3d.station_terms && model("taiwan_h14_1d").station_terms);
    let swarm = model("swarm_default");
    assert_eq!(
        (swarm.scope.as_str(), swarm.region.as_str()),
        ("generic", "generic")
    );
    assert_eq!(model("scsn_hk").kind, "layers");
    // What the page reads.
    let json = serde_json::to_value(&view).expect("json");
    let depth_phases = model("ak135_depth_phases");
    assert_eq!(
        (depth_phases.kind.as_str(), depth_phases.scope.as_str()),
        ("depth_phase_table", "global")
    );
    assert!(!depth_phases.locatable);
    assert_eq!(
        json["velocity_models"][3],
        json!({
            "id": "taiwan_1d",
            "name": "Taiwan 1-D",
            "scope": "regional",
            "region": "taiwan",
            "kind": "layers",
            "locatable": true,
            "station_terms": true,
        })
    );
}

/// A stored model id this build does not bundle reads as the default
/// model, and the section stays writable; a `set` naming one is still
/// refused.
#[test]
fn an_unknown_stored_model_reads_as_the_default() {
    let cs = store();
    cs.store()
        .write(|tx| {
            tx.put_section(
                "locate",
                1,
                &json!({ "model": "taiwan_3d_v0", "station_terms": false }),
            )
        })
        .expect("seed");
    let view = cs.view().expect("view");
    assert_eq!(view.locate.model, "taiwan_h14_1d");
    assert!(!view.locate.station_terms);
    let view = set(&cs, "locate", json!({ "station_terms": true })).expect("set");
    assert_eq!(view.locate.model, "taiwan_h14_1d");
    assert!(view.locate.station_terms);
    assert_eq!(stored(&cs, "locate")["model"], "taiwan_h14_1d");
    assert!(matches!(
        set(&cs, "locate", json!({ "model": "taiwan_3d_v0" })),
        Err(ConfigError::Invalid(_))
    ));
    // Japan's model is a bundled one.
    let view = set(&cs, "locate", json!({ "model": "jma2020b" })).expect("jma");
    assert_eq!(view.locate.model, "jma2020b");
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
        ("locate", json!({ "model": "tw_ps_h14", "station_terms": false }), vec![]),
        ("locate", json!({ "model": "taiwan_1d" }), vec![]),
        ("locate", json!({ "model": "swarm_default" }), vec![]),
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
        ("display", json!({ "density": "compact" }), vec![]),
        ("display", json!({ "density": "standard" }), vec![]),
        ("display", json!({ "density": "spacious" }), vec![]),
        ("display", json!({ "density": "huge" }), vec![(Val, "density")]),
        ("display", json!({ "density": "Compact" }), vec![(Val, "density")]),
        ("display", json!({ "density": 1 }), vec![(Val, "density")]),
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
        ("map", json!({ "mode": "intensity", "intensity_scale": "lpgm" }), vec![]),
        ("map", json!({ "mode": "intensity", "intensity_scale": "cwa_old" }), vec![]),
        ("map", json!({ "intensity_scale": "cwa-old" }), vec![(Val, "intensity_scale")]),
        ("map", json!({ "mode": "shake" }), vec![(Val, "mode")]),
        ("map", json!({ "intensity_scale": "MMI" }), vec![(Val, "intensity_scale")]),
        // app-validated: only the size
        ("keybindings", json!({ "overrides": { "wave.zoom_in": { "key": "=" }, "nope": 5 } }), vec![]),
        ("keybindings", json!({ "overrides": 5 }), vec![]),
        ("workspace", json!({ "rows": "anything", "top": { "dead": true } }), vec![]),
        // workspace: the side column widths are typed and range-checked
        ("workspace", json!({ "left_width_px": 240, "right_width_px": 720 }), vec![]),
        ("workspace", json!({ "left_width_px": 680, "right_width_px": 280 }), vec![]),
        ("workspace", json!({ "left_width_px": 239 }), vec![(Val, "left_width_px")]),
        ("workspace", json!({ "left_width_px": 681 }), vec![(Val, "left_width_px")]),
        ("workspace", json!({ "right_width_px": 279 }), vec![(Val, "right_width_px")]),
        ("workspace", json!({ "right_width_px": 721 }), vec![(Val, "right_width_px")]),
        ("workspace", json!({ "left_width_px": 320.5 }), vec![(Val, "left_width_px")]),
        ("workspace", json!({ "left_width_px": -320 }), vec![(Val, "left_width_px")]),
        ("workspace", json!({ "right_width_px": "340" }), vec![(Val, "right_width_px")]),
        ("workspace", json!({ "left_width_px": null }), vec![(Val, "left_width_px")]),
        ("workspace", json!({ "left_width_px": 100, "right_width_px": 1000 }), vec![(Val, "left_width_px"), (Val, "right_width_px")]),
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
    // `DataSourceConfig::normalize`: poll clamped to 3 s, no paired FDSN → SeedLink only.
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
fn fields_this_build_does_not_know_survive_an_import() {
    let cs = store();
    let seed = |section: &str, data: Value| {
        cs.store()
            .write(|tx| tx.put_section(section, 1, &data))
            .expect("seed");
    };
    seed("channel_prefs", json!({ "channels": {}, "local_x": 1 }));
    seed("general", json!({ "theme": "light", "local_x": 1 }));
    let a = archive(json!({
        "channel_prefs": env(json!({ "channels": {}, "file_x": 2 })),
        "general": env(json!({ "theme": "dark", "file_x": 2 })),
    }));
    let modes = [
        ("channel_prefs", ImportMode::Merge),
        ("general", ImportMode::Overwrite),
    ];
    apply(cs.store(), &codecs(), &a, &plan(&modes)).expect("apply");
    let merged = stored(&cs, "channel_prefs");
    assert_eq!(
        (&merged["local_x"], &merged["file_x"]),
        (&json!(1), &json!(2))
    );
    let replaced = stored(&cs, "general");
    assert_eq!(replaced["theme"], "dark");
    assert_eq!(replaced["file_x"], 2);
    assert!(
        replaced.get("local_x").is_none(),
        "an overwrite is the file's"
    );
}

#[test]
fn a_codec_refuses_a_mode_its_section_does_not_have() {
    let cs = store();
    let general = codec("general");
    let data = json!({ "theme": "light" });
    let previewed = cs
        .store()
        .read(|c| general.preview(c, &data, ImportMode::Merge))
        .expect("preview");
    assert_eq!(previewed.problems[0].code, ProblemCode::InvalidSection);
    assert_eq!(previewed.diff, SectionDiff::Fields(Vec::new()));
    let import = |mode| {
        cs.store()
            .write(|tx| general.import(tx, data.clone(), mode))
    };
    assert!(import(ImportMode::Merge).is_err());
    assert!(import(ImportMode::Skip).expect("skip").is_noop());
    assert_eq!(stored(&cs, "general"), Value::Null, "nothing was written");
    assert_eq!(import(ImportMode::Overwrite).expect("import").changed, 1);
    assert_eq!(import(ImportMode::Overwrite).expect("again").unchanged, 1);
}

/// A stored section that does not decode reads as the defaults, and the next
/// write of it stores a whole valid one.
#[test]
fn a_damaged_section_reads_as_the_defaults_and_is_repaired_by_a_write() {
    let cs = store();
    cs.store()
        .write(|tx| tx.put_section("general", 1, &json!({ "theme": 5, "added_later": 7 })))
        .expect("seed");
    let view = cs.view().expect("view");
    assert!(view.read_only_sections.is_empty());
    assert_eq!(view.section_revisions["general"], 1);
    assert_same(
        &serde_json::to_value(&view.general).expect("json"),
        &default_sections()["general"],
        "defaults",
    );
    set(&cs, "general", json!({ "locale": "en" })).expect("set");
    let mut want = default_sections()["general"].clone();
    want["locale"] = json!("en");
    want["added_later"] = json!(7);
    assert_same(&stored(&cs, "general"), &want, "repaired");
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
    set_workspace(&cs, json!({ "live_span_s": 120 }), 0).expect("workspace");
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

// ----------------------------------------------------------------- density

#[test]
fn display_density_defaults_to_compact_and_is_validated() {
    let cs = store();
    let view = cs.view().expect("view");
    assert_eq!(view.display.density, Density::Compact);
    assert_eq!(
        serde_json::to_value(&view.display).expect("json")["density"],
        "compact"
    );
    // A stored display section without the field reads as compact.
    cs.store()
        .write(|tx| tx.put_section("display", 1, &json!({ "pick_display": "current" })))
        .expect("seed");
    assert_eq!(cs.view().expect("view").display.density, Density::Compact);

    for (text, density) in [
        ("standard", Density::Standard),
        ("spacious", Density::Spacious),
        ("compact", Density::Compact),
    ] {
        let view = set(&cs, "display", json!({ "density": text })).expect("set");
        assert_eq!(view.display.density, density);
        assert_eq!(stored(&cs, "display")["density"], text);
        // The other fields stay.
        assert_eq!(stored(&cs, "display")["pick_display"], "current");
    }

    let revision = cs.view().expect("view").revision;
    let Err(ConfigError::Invalid(problems)) = set(&cs, "display", json!({ "density": "roomy" }))
    else {
        panic!("an unknown density must be refused");
    };
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].code, ProblemCode::InvalidValue);
    assert_eq!(problems[0].path.as_deref(), Some("density"));
    assert_eq!(cs.view().expect("view").revision, revision);
    assert_eq!(stored(&cs, "display")["density"], "compact");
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
            // `codecs()` leaves out the responses codec; `backup_codecs()` has it.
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

// ------------------------------------------------- shell sections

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
        base_revision: None,
    });
    assert!(matches!(refused, Err(ConfigError::NotSettable { .. })));
}

/// `set{workspace}` with `base_revision` (docs/STATE.md, "Commands").
fn set_workspace(cs: &ConfigStore, patch: Value, base: u64) -> Result<ConfigView, ConfigError> {
    cs.apply(cmd(json!({
        "type": "set",
        "section": "workspace",
        "patch": patch,
        "base_revision": base,
    })))
}

fn cmd(value: Value) -> ConfigCommand {
    serde_json::from_value(value).expect("a config command")
}

/// The reply to `set` is the view of its own commit, never one that also
/// holds a later write from another thread (a settings import in another
/// window): the main window takes the reply's `workspace` revision as its
/// own, and a later one would hide the import from it (docs/STATE.md, "Commands").
///
/// The other writer holds the store's only reader while it waits for the
/// save's commit, then commits too: a reply read after the save's write
/// would wait for that reader and see the other commit.
#[test]
fn a_set_reply_is_the_view_of_its_own_commit() {
    let dir = std::env::temp_dir().join(format!(
        "qn-config-own-commit-{}-{}",
        std::process::id(),
        qn_core::time::now().to_bits()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let options = StoreOptions {
        readers: 1,
        watch_interval: None,
        ..StoreOptions::default()
    };
    let store = Store::open_with(dir.join("quakeneko.db"), options).expect("store");
    let cs = ConfigStore::new(store.clone());
    let changes = cs.subscribe();
    let (holding, held) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        store.read(|_reader| {
            holding.send(()).expect("signal");
            while let Ok(change) = changes.recv() {
                if change.sections.iter().any(|s| s == "workspace") {
                    break;
                }
            }
            store.write(|tx| {
                tx.touch_section("general");
                Ok::<_, StoreError>(())
            })
        })
    });
    held.recv().expect("the other writer holds the reader");

    let reply = set_workspace(&cs, json!({ "live_span_s": 60 }), 0).expect("workspace");
    other.join().expect("the other writer").expect("its write");
    let own = reply.section_revisions["workspace"];
    assert_eq!(reply.revision, own, "the reply holds a later commit");
    assert_eq!(
        cs.view().expect("view").revision,
        own + 1,
        "the other write came after the save"
    );
    drop(cs);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `set{workspace}` is a compare-and-set on the section's revision: it needs
/// the revision the window last loaded or saved, and a different stored one
/// (an import from another window) refuses it with `stale_revision`, writing
/// nothing (docs/STATE.md, "Commands"). Other sections check a base only when given.
#[test]
fn set_workspace_refuses_a_stale_base_revision() {
    let cs = store();
    let missing = cs.apply(ConfigCommand::Set {
        section: "workspace".into(),
        patch: obj(json!({ "live_span_s": 120 })),
        base_revision: None,
    });
    assert!(
        matches!(missing, Err(ConfigError::BaseRevisionRequired(ref s)) if s == "workspace"),
        "{missing:?}"
    );
    assert_eq!(cs.store().revision().expect("revision"), 0);

    // Not stored yet: the base is 0.
    let first = set_workspace(&cs, json!({ "live_span_s": 120 }), 0).expect("first save");
    let saved = first.section_revisions["workspace"];
    assert_eq!(saved, first.revision);
    assert!(set_workspace(&cs, json!({ "live_span_s": 60 }), 0).is_err());

    // An import replaces the layout under a new revision.
    let imported = set_workspace(&cs, json!({ "live_span_s": 900 }), saved).expect("import");
    let at = imported.section_revisions["workspace"];
    let before = cs.store().revision().expect("revision");

    // The window's save from the old base is refused, with its code.
    let stale = set_workspace(&cs, json!({ "live_span_s": 60 }), saved);
    match &stale {
        Err(ConfigError::StaleRevision {
            section,
            base,
            stored,
        }) => {
            assert_eq!((section.as_str(), *base, *stored), ("workspace", saved, at));
        }
        other => panic!("not refused as stale: {other:?}"),
    }
    let message = stale.expect_err("refused").to_string();
    assert!(
        message.starts_with(config::STALE_REVISION),
        "the message starts with the code: {message}"
    );
    assert_eq!(cs.store().revision().expect("revision"), before);
    assert_eq!(stored(&cs, "workspace")["live_span_s"], 900);

    // From the revision it loads again, the save goes through.
    let next = set_workspace(&cs, json!({ "live_span_s": 60 }), at).expect("save");
    assert_eq!(next.section_revisions["workspace"], next.revision);
    assert_eq!(stored(&cs, "workspace")["live_span_s"], 60);

    // Another section: no base is fine; a given one is checked.
    set(&cs, "map", json!({ "base": "terrain" })).expect("map");
    let map_at = cs.view().expect("view").section_revisions["map"];
    let refused = cs.apply(cmd(json!({
        "type": "set", "section": "map", "patch": { "base": "streets" },
        "base_revision": map_at - 1,
    })));
    assert!(
        matches!(refused, Err(ConfigError::StaleRevision { .. })),
        "{refused:?}"
    );
    cs.apply(cmd(json!({
        "type": "set", "section": "map", "patch": { "base": "streets" },
        "base_revision": map_at,
    })))
    .expect("map from its revision");
}

/// The `workspace` section's side column widths (docs/SETTINGS_FORMAT.md
/// 4.12): typed with a default, kept through a store round trip, and refused
/// outside their range; the rest of the section stays as the app wrote it.
#[test]
fn workspace_widths_default_round_trip_and_range() {
    use config::{
        DEFAULT_LEFT_WIDTH_PX, DEFAULT_RIGHT_WIDTH_PX, LEFT_WIDTH_RANGE, RIGHT_WIDTH_RANGE,
        WorkspaceDoc,
    };
    assert_eq!((DEFAULT_LEFT_WIDTH_PX, DEFAULT_RIGHT_WIDTH_PX), (320, 340));
    assert_eq!(
        (LEFT_WIDTH_RANGE, RIGHT_WIDTH_RANGE),
        ((240, 680), (280, 720))
    );

    // Default: the page's `LEFT_WIDTH` and `RIGHT_WIDTH` defaults, snake_case.
    let doc = WorkspaceDoc::default();
    assert_eq!((doc.left_width_px, doc.right_width_px), (320, 340));
    let json = serde_json::to_value(&doc).expect("json");
    assert_eq!(json["left_width_px"], 320);
    assert_eq!(json["right_width_px"], 340);
    assert!(json["rows"].is_array());
    // A missing width reads as its default; other fields stay as they are.
    let partial: WorkspaceDoc =
        serde_json::from_value(json!({ "live_span_s": 120, "top": 1 })).expect("partial");
    assert_eq!((partial.left_width_px, partial.right_width_px), (320, 340));
    assert_eq!(
        Value::Object(partial.rest),
        json!({ "live_span_s": 120, "top": 1 })
    );

    // Serde round trip.
    let custom: WorkspaceDoc = serde_json::from_value(json!({
        "left_width_px": 455, "right_width_px": 612, "left": { "tab": "channels" },
    }))
    .expect("custom");
    assert_eq!((custom.left_width_px, custom.right_width_px), (455, 612));
    let back: WorkspaceDoc =
        serde_json::from_value(serde_json::to_value(&custom).expect("json")).expect("back");
    assert_eq!(back, custom);

    // A fresh store's workspace holds the defaults, also after a patch
    // without the widths.
    let cs = store();
    let get = |cs: &ConfigStore| {
        cs.apply(ConfigCommand::Get {
            include: vec![config::ViewPart::Workspace],
        })
        .expect("get")
        .workspace
        .expect("workspace")
    };
    let fresh = get(&cs);
    assert_eq!(
        (&fresh["left_width_px"], &fresh["right_width_px"]),
        (&json!(320), &json!(340))
    );
    let first = set_workspace(&cs, json!({ "live_span_s": 120 }), 0).expect("save");
    assert_eq!(stored(&cs, "workspace")["left_width_px"], 320);
    assert_eq!(stored(&cs, "workspace")["right_width_px"], 340);

    // Store round trip: saved, stored and read back as the app sent them.
    let at = first.section_revisions["workspace"];
    let saved = set_workspace(
        &cs,
        json!({ "left_width_px": 455, "right_width_px": 612 }),
        at,
    )
    .expect("widths");
    let ws = get(&cs);
    assert_eq!(
        (&ws["left_width_px"], &ws["right_width_px"]),
        (&json!(455), &json!(612))
    );
    assert_eq!(ws["live_span_s"], 120, "the other fields are kept");
    assert_eq!(stored(&cs, "workspace")["left_width_px"], 455);

    // Out of range or of the wrong type: refused, with the field's path, and
    // nothing is written.
    let at = saved.section_revisions["workspace"];
    let before = cs.store().revision().expect("revision");
    for (patch, path) in [
        (json!({ "left_width_px": 239 }), "left_width_px"),
        (json!({ "left_width_px": 681 }), "left_width_px"),
        (json!({ "right_width_px": 279 }), "right_width_px"),
        (json!({ "right_width_px": 721 }), "right_width_px"),
        (json!({ "right_width_px": 400.5 }), "right_width_px"),
        (json!({ "left_width_px": "wide" }), "left_width_px"),
    ] {
        match set_workspace(&cs, patch.clone(), at) {
            Err(ConfigError::Invalid(problems)) => {
                let paths: Vec<Option<&str>> = problems.iter().map(|p| p.path.as_deref()).collect();
                assert_eq!(paths, [Some(path)], "{patch}");
                assert_eq!(problems[0].code, ProblemCode::InvalidValue, "{patch}");
                assert_eq!(problems[0].section.as_deref(), Some("workspace"), "{patch}");
            }
            other => panic!("{patch} not refused: {other:?}"),
        }
    }
    let err = codec("workspace")
        .validate(&json!({ "left_width_px": 100 }))
        .expect_err("too narrow");
    assert_eq!(err[0].message, "must be between 240 and 680, got 100");
    assert_eq!(cs.store().revision().expect("revision"), before);
    let kept = get(&cs);
    assert_eq!(
        (&kept["left_width_px"], &kept["right_width_px"]),
        (&json!(455), &json!(612))
    );

    // The limits themselves are accepted.
    set_workspace(
        &cs,
        json!({ "left_width_px": 240, "right_width_px": 720 }),
        at,
    )
    .expect("the limits");
}

/// `sources()` reads the list alone, in priority order: the built-ins at
/// first, an upserted source after them at once.
#[test]
fn sources_reads_the_stored_list() {
    let cs = store();
    assert_eq!(cs.sources().expect("sources"), builtin_sources());
    upsert(&cs, custom_source("extra")).expect("upsert");
    let sources = cs.sources().expect("sources");
    assert_eq!(sources, cs.view().expect("view").sources);
    let ids: Vec<&str> = sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids.last(), Some(&"extra"));
    assert_eq!(sources.len(), builtin_sources().len() + 1);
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

// ---------------------------------------------------------------- discord

const DISCORD_TOKEN: &str = "Zx9-SECRET_token";

fn webhook_url(id: u64) -> String {
    format!("https://discord.com/api/webhooks/{id}/{DISCORD_TOKEN}")
}

/// The `discord` section: up to five webhooks with valid Discord URLs, a
/// label, a threshold in range; `update_mode` and `image_theme`. Every
/// refusal names its path, and none repeats a URL's token.
#[test]
fn discord_settings_are_validated_without_echoing_the_token() {
    let cs = store();
    let view = cs.view().expect("view");
    assert!(view.discord.webhooks.is_empty());
    assert_eq!(view.limits.discord.max_webhooks, 5);
    let hook = |id: u64| json!({ "label": "主頻道", "url": webhook_url(id), "min_magnitude": 3.5 });
    let refused = |patch: Value| -> Vec<(ProblemCode, Option<String>, String)> {
        match set(&cs, "discord", patch) {
            Err(ConfigError::Invalid(problems)) => problems
                .into_iter()
                .map(|p| (p.code, p.path, p.message))
                .collect(),
            other => panic!("not refused: {other:?}"),
        }
    };
    let cases: Vec<(Value, ProblemCode, &str)> = vec![
        (
            json!({ "webhooks": [{ "url": format!("https://evil.example/api/webhooks/1/{DISCORD_TOKEN}") }] }),
            ProblemCode::InvalidValue,
            "webhooks[0].url",
        ),
        (
            json!({ "webhooks": [{ "url": format!("http://discord.com/api/webhooks/1/{DISCORD_TOKEN}") }] }),
            ProblemCode::InvalidValue,
            "webhooks[0].url",
        ),
        (
            json!({ "webhooks": [hook(1), hook(2), hook(3), hook(4), hook(5), hook(6)] }),
            ProblemCode::InvalidValue,
            "webhooks",
        ),
        (
            json!({ "webhooks": [{ "url": webhook_url(1), "min_magnitude": 11.0 }] }),
            ProblemCode::InvalidValue,
            "webhooks[0].min_magnitude",
        ),
        (
            json!({ "webhooks": [hook(7), hook(7)] }),
            ProblemCode::DuplicateKey,
            "webhooks[1].url",
        ),
        (
            json!({ "webhooks": [{ "url": webhook_url(1), "label": "x".repeat(101) }] }),
            ProblemCode::InvalidValue,
            "webhooks[0].label",
        ),
        (
            json!({ "webhooks": [{ "url": webhook_url(1), "min_magnitude": webhook_url(1) }] }),
            ProblemCode::InvalidValue,
            "webhooks[0].min_magnitude",
        ),
        (
            json!({ "webhooks": [{ "url": 5 }] }),
            ProblemCode::InvalidValue,
            "webhooks[0].url",
        ),
        (
            json!({ "webhooks": webhook_url(1) }),
            ProblemCode::InvalidValue,
            "webhooks",
        ),
        (
            json!({ "update_mode": webhook_url(1) }),
            ProblemCode::InvalidValue,
            "update_mode",
        ),
        (
            json!({ "image_theme": "sepia" }),
            ProblemCode::InvalidValue,
            "image_theme",
        ),
    ];
    for (patch, code, path) in cases {
        let problems = refused(patch.clone());
        assert!(
            problems
                .iter()
                .any(|(c, p, _)| *c == code && p.as_deref() == Some(path)),
            "{path}: {problems:?}"
        );
        for (_, _, message) in &problems {
            assert!(!message.contains(DISCORD_TOKEN), "{path}: {message}");
        }
        let text = set(&cs, "discord", patch).expect_err("refused").to_string();
        assert!(!text.contains(DISCORD_TOKEN), "{path}: {text}");
    }
    assert_eq!(stored(&cs, "discord"), Value::Null, "nothing was written");
}

/// A valid `discord` section is stored trimmed, comes back in the view
/// with its URLs in full (the settings page edits them), and stays across
/// a reopened store. It is never written to a settings archive.
#[test]
fn discord_settings_persist_and_never_reach_an_archive() {
    let dir = std::env::temp_dir().join(format!(
        "qn-config-discord-{}-{}",
        std::process::id(),
        qn_core::time::now().to_bits()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("quakeneko.db");
    let options = || StoreOptions {
        watch_interval: None,
        ..StoreOptions::default()
    };
    {
        let cs = ConfigStore::new(Store::open_with(&path, options()).expect("store"));
        let view = set(
            &cs,
            "discord",
            json!({
                "webhooks": [
                    { "label": "  主頻道 ", "url": format!(" {} ", webhook_url(11)) },
                    { "label": "大地震", "url": webhook_url(12), "enabled": false, "min_magnitude": 5 },
                ],
                "update_mode": "edit",
                "image_theme": "light",
            }),
        )
        .expect("set");
        let d = &view.discord;
        assert_eq!(d.webhooks.len(), 2);
        assert_eq!(d.webhooks[0].label, "主頻道");
        assert_eq!(d.webhooks[0].url, webhook_url(11));
        assert!(d.webhooks[0].enabled);
        assert_eq!(d.webhooks[0].min_magnitude, 3.0);
        assert!(!d.webhooks[1].enabled);
        assert_eq!(d.webhooks[1].min_magnitude, 5.0);
        assert_eq!(d.update_mode, qn_engine::UpdateMode::Edit);
        assert_eq!(d.image_theme, qn_engine::ImageTheme::Light);
        assert!(view.section_revisions.contains_key("discord"));
        assert_eq!(cs.discord().expect("discord"), view.discord);
        // A shallow patch keeps the rest.
        let view = set(&cs, "discord", json!({ "update_mode": "new" })).expect("patch");
        assert_eq!(view.discord.webhooks.len(), 2);
        assert_eq!(view.discord.update_mode, qn_engine::UpdateMode::New);
        // Not in the backup registry: no archive carries it.
        assert!(codecs().iter().all(|c| c.name() != "discord"));
        assert!(
            config::backup_codecs()
                .iter()
                .all(|c| c.name() != "discord")
        );
        assert!(!default_sections().contains_key("discord"));
        let out =
            export(cs.store(), &codecs(), None, &ArchiveOptions::new("t", 0)).expect("export");
        let a = read_archive(&out.bytes).expect("read");
        assert!(a.section("discord").is_none());
        let text = String::from_utf8_lossy(&out.bytes).to_string();
        assert!(!text.contains(DISCORD_TOKEN));
        assert!(
            export(
                cs.store(),
                &codecs(),
                Some(&["discord"]),
                &ArchiveOptions::new("t", 0)
            )
            .is_err()
        );
    }
    let cs = ConfigStore::new(Store::open_with(&path, options()).expect("reopened"));
    let d = cs.discord().expect("discord");
    assert_eq!(d.webhooks[1].url, webhook_url(12));
    assert_eq!(d.webhooks[0].label, "主頻道");
    assert_eq!(d.update_mode, qn_engine::UpdateMode::New);
    assert_eq!(d.image_theme, qn_engine::ImageTheme::Light);
    drop(cs);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `discord_test` is a runtime command: the store refuses it, and its JSON
/// takes `index` or `url`.
#[test]
fn discord_test_is_a_runtime_command() {
    for text in [
        r#"{"type":"discord_test","index":2}"#,
        r#"{"type":"discord_test","url":"https://discord.com/api/webhooks/1/abc"}"#,
    ] {
        let cmd: ConfigCommand = serde_json::from_str(text).expect(text);
        let back: ConfigCommand =
            serde_json::from_value(serde_json::to_value(&cmd).expect("json")).expect("round trip");
        assert_eq!(back, cmd, "{text}");
        assert!(matches!(
            store().apply(cmd),
            Err(ConfigError::Runtime("discord_test"))
        ));
    }
    let cmd: ConfigCommand =
        serde_json::from_str(r#"{"type":"discord_test","index":0}"#).expect("index");
    assert_eq!(
        cmd,
        ConfigCommand::DiscordTest {
            index: Some(0),
            url: None
        }
    );
}
