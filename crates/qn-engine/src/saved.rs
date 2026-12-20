//! The event folder: saved events as JSON, their listing, and exports.
//!
//! A saved event is a `qn_pipeline::event_json` document with one extra
//! top-level object, `session`, holding what the event file format has no
//! place for: the catalogue reference, the event it was reviewed from
//! (`source`, `{"kind": "auto", "id": …}`), the scope, the theoretical
//! arrivals, the stale flags and the magnitudes' saturation and region flags
//! (`magnitude_qualifiers`, `[{"mag_type": "Mw", "lower_bound": true,
//! "bound_reason": "spectral_saturation", "out_of_region": false}]`; the
//! magnitudes themselves stay numbers). Readers of the plain format ignore it, and
//! files without it (written by `qn-pipeline` directly) still open.
//!
//! Files are named `YYYYMMDDTHHMMSSZ_<id>.json`. Only a plain file name inside
//! the folder can be opened: separators, `..`, and links that lead outside are
//! refused.

use std::path::{Component, Path, PathBuf};

use qn_core::{Epoch, Event};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::event::{EventSource, Reference, SavedState, Scope};
use crate::frame::ArrivalMark;
use qn_pipeline::magnitude::MagnitudeQualifier;

/// Top-level key of the extra object in a saved event.
const SESSION_KEY: &str = "session";

/// One event file in the folder, as the `saved_events` notice lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SavedEvent {
    /// File name inside the folder. `open_event` takes this.
    pub path: String,
    /// The catalogue place when there is one, else the file name without `.json`.
    pub name: String,
    /// Origin time, else the first pick time.
    pub time: Option<Epoch>,
    pub magnitude: Option<f64>,
    pub mag_type: Option<String>,
    pub n_picks: usize,
    pub located: bool,
    /// The epicentre, when located.
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// The event it was reviewed from (an automatic event), when its file
    /// says so.
    pub source: Option<EventSource>,
}

/// The `saved_events` notice. `items` are newest first.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SavedEventsView {
    pub dir: String,
    pub items: Vec<SavedEvent>,
}

/// File formats [`crate::EngineCommand::ExportEvent`] writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// HYPO71 phase cards, `.hypo71`.
    Hypo71,
    /// QuakeML 1.2, `.xml`.
    Quakeml,
    /// The saved event itself, `.json`.
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Hypo71 => "hypo71",
            Self::Quakeml => "xml",
            Self::Json => "json",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hypo71 => "hypo71",
            Self::Quakeml => "quakeml",
            Self::Json => "json",
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct SessionFile {
    #[serde(default)]
    reference: Option<Reference>,
    /// Read on its own ([`source_of`]): one that does not parse is no
    /// source, not a broken session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<Value>,
    #[serde(default)]
    scope: Option<Scope>,
    #[serde(default)]
    arrivals: Vec<ArrivalFile>,
    #[serde(default)]
    fallback_1d: bool,
    #[serde(default)]
    origin_stale: bool,
    #[serde(default)]
    magnitudes_stale: bool,
    /// Read on its own ([`qualifiers_of`]): flags that do not parse are no
    /// flags, not a broken session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    magnitude_qualifiers: Option<Value>,
}

#[derive(Serialize, Deserialize)]
struct ArrivalFile {
    station: String,
    phase: String,
    time: f64,
}

/// The JSON text of a saved event.
pub fn encode(event: &Event, state: &SavedState) -> Result<String, String> {
    let text = qn_pipeline::event_json::event_to_json(event).map_err(|err| err.to_string())?;
    let mut doc: Value = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    let source = state
        .source
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|err| err.to_string())?;
    let session = SessionFile {
        reference: state.reference.clone(),
        source,
        scope: state.scope.clone(),
        arrivals: state
            .arrivals
            .iter()
            .filter(|(_, mark)| mark.time.is_finite())
            .map(|(station, mark)| ArrivalFile {
                station: station.clone(),
                phase: mark.phase.clone(),
                time: mark.time,
            })
            .collect(),
        fallback_1d: state.fallback_1d,
        origin_stale: state.origin_stale,
        magnitudes_stale: state.magnitudes_stale,
        magnitude_qualifiers: (!state.magnitude_qualifiers.is_empty())
            .then(|| serde_json::to_value(&state.magnitude_qualifiers))
            .transpose()
            .map_err(|err| err.to_string())?,
    };
    let Value::Object(map) = &mut doc else {
        return Err("event document is not an object".into());
    };
    map.insert(
        SESSION_KEY.into(),
        serde_json::to_value(session).map_err(|err| err.to_string())?,
    );
    serde_json::to_string_pretty(&doc).map_err(|err| err.to_string())
}

/// Reads a saved event. A document without `session` (or with a broken one)
/// opens with an empty [`SavedState`].
pub fn decode(text: &str) -> Result<(Event, SavedState), String> {
    let event = qn_pipeline::event_json::event_from_json(text).map_err(|err| err.to_string())?;
    let session = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|doc| doc.get(SESSION_KEY).cloned())
        .and_then(|value| serde_json::from_value::<SessionFile>(value).ok())
        .unwrap_or_default();
    let scope = session
        .scope
        .filter(|scope| scope.t0.is_finite() && scope.t1.is_finite() && scope.t1 > scope.t0);
    let state = SavedState {
        reference: session.reference,
        source: source_of(session.source),
        scope,
        arrivals: session
            .arrivals
            .into_iter()
            .map(|arrival| {
                (
                    arrival.station,
                    ArrivalMark {
                        phase: arrival.phase,
                        time: arrival.time,
                    },
                )
            })
            .collect(),
        fallback_1d: session.fallback_1d,
        origin_stale: session.origin_stale,
        magnitudes_stale: session.magnitudes_stale,
        magnitude_qualifiers: qualifiers_of(session.magnitude_qualifiers),
    };
    Ok((event, state))
}

/// The `magnitude_qualifiers` of a session: empty when absent or not a list
/// of flags this build reads.
fn qualifiers_of(value: Option<Value>) -> Vec<MagnitudeQualifier> {
    value
        .and_then(|value| serde_json::from_value::<Vec<MagnitudeQualifier>>(value).ok())
        .unwrap_or_default()
}

/// The `source` of a session: `None` when absent, or when it is not a
/// source this build knows (another kind, no id).
fn source_of(value: Option<Value>) -> Option<EventSource> {
    value
        .and_then(|value| serde_json::from_value::<EventSource>(value).ok())
        .filter(|source| !source.id.trim().is_empty())
}

/// The time a file is named after: the origin time, else the first pick.
pub fn event_time(event: &Event) -> Option<Epoch> {
    event
        .origin
        .as_ref()
        .map(|origin| origin.hypo.time)
        .filter(|t| t.is_finite())
        .or_else(|| {
            event
                .picks
                .iter()
                .map(|pick| pick.time)
                .filter(|t| t.is_finite())
                .reduce(f64::min)
        })
}

/// `YYYYMMDDTHHMMSSZ_<id>.json`.
pub fn file_name(time: Epoch, id: &str) -> String {
    format!(
        "{}_{id}.json",
        qn_core::time::format(time.floor(), "%Y%m%dT%H%M%SZ")
    )
}

/// `name`, or `<stem>_2.json`, `<stem>_3.json` … when that file already exists.
pub fn unused_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let stem = name.strip_suffix(".json").unwrap_or(name);
    (2..10_000)
        .map(|n| format!("{stem}_{n}.json"))
        .find(|candidate| !dir.join(candidate).exists())
        .unwrap_or_else(|| name.to_string())
}

/// The file `name` inside `dir`. Refuses anything but one plain `.json` file
/// name, and a link that resolves outside the folder.
pub fn resolve(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let plain = {
        let mut parts = Path::new(name).components();
        matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        )
    };
    let ok = plain
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && name.ends_with(".json");
    if !ok {
        return Err(format!("{name:?} is not a file in the event folder"));
    }
    let path = dir.join(name);
    if let (Ok(real_dir), Ok(real)) = (dir.canonicalize(), path.canonicalize())
        && !real.starts_with(&real_dir)
    {
        return Err(format!("{name:?} leads outside the event folder"));
    }
    Ok(path)
}

/// Writes through a temporary file in the same folder, then renames it.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|err| format!("{}: {err}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {err}", path.display())
    })
}

/// The headline magnitude ([`qn_pipeline::magnitude::headline_magnitude`])
/// with the flags saved with it (`measured`), as the workspace shows it
/// once opened.
fn listed_magnitude(event: &Event, measured: &[MagnitudeQualifier]) -> Option<(f64, String)> {
    qn_pipeline::magnitude::event_headline(event, measured)
        .map(|mag| (mag.value, mag.mag_type.to_string()))
}

/// Every readable `.json` event in `dir`, newest first. A missing folder is
/// empty. Files that do not parse are skipped and named in the second list.
pub fn list(dir: &Path) -> (Vec<SavedEvent>, Vec<String>) {
    let mut items = Vec::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (items, problems);
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.ends_with(".json") || name.starts_with('.') {
            continue;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let text = match std::fs::read_to_string(entry.path()) {
            Ok(text) => text,
            Err(err) => {
                problems.push(format!("saved event {name}: {err}"));
                continue;
            }
        };
        let (event, state) = match decode(&text) {
            Ok(decoded) => decoded,
            Err(err) => {
                problems.push(format!("saved event {name}: {err}"));
                continue;
            }
        };
        let stem = name.strip_suffix(".json").unwrap_or(&name).to_string();
        let display = state
            .reference
            .as_ref()
            .map(|reference| reference.place.trim().to_string())
            .filter(|place| !place.is_empty())
            .unwrap_or(stem);
        let magnitude = listed_magnitude(&event, &state.magnitude_qualifiers);
        let epicentre = event
            .origin
            .as_ref()
            .map(|origin| (origin.hypo.lat, origin.hypo.lon))
            .filter(|(lat, lon)| lat.is_finite() && lon.is_finite());
        items.push(SavedEvent {
            path: name,
            name: display,
            time: event_time(&event),
            magnitude: magnitude.as_ref().map(|(value, _)| *value),
            mag_type: magnitude.map(|(_, kind)| kind),
            n_picks: event.picks.len(),
            located: event.origin.is_some(),
            lat: epicentre.map(|(lat, _)| lat),
            lon: epicentre.map(|(_, lon)| lon),
            source: state.source,
        });
    }
    items.sort_by(|a, b| match (a.time, b.time) {
        (Some(x), Some(y)) => y.total_cmp(&x).then_with(|| b.path.cmp(&a.path)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.path.cmp(&a.path),
    });
    (items, problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{MagType, Magnitude, Nslc, Origin, Phase, Pick};

    pub(crate) fn temp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-engine-saved-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn event_with(picks: &[(f64, &str)], origin_time: Option<f64>, ml: Option<f64>) -> Event {
        let mut event = Event {
            id: "e1".into(),
            ..Event::default()
        };
        for (t, sta) in picks {
            event
                .picks
                .push(Pick::manual(Nslc::new("TW", sta, "", "BHZ"), Phase::P, *t));
        }
        if let Some(t) = origin_time {
            let mut origin = Origin {
                rms: f64::NAN,
                ..Origin::default()
            };
            origin.hypo.time = t;
            origin.hypo.lat = 23.0;
            origin.hypo.lon = 121.0;
            event.origin = Some(origin);
        }
        if let Some(value) = ml {
            event.magnitudes.push(Magnitude {
                mag_type: MagType::Mw,
                value: value + 1.0,
                uncertainty: f64::NAN,
                station_magnitudes: Vec::new(),
            });
            event.magnitudes.push(Magnitude {
                mag_type: MagType::ML,
                value,
                uncertainty: 0.1,
                station_magnitudes: Vec::new(),
            });
        }
        event
    }

    fn state() -> SavedState {
        SavedState {
            reference: Some(Reference {
                catalog_id: "us1".into(),
                time: 1_000.0,
                lat: 23.5,
                lon: 121.5,
                depth_km: None,
                magnitude: Some(4.6),
                mag_type: Some("mb".into()),
                place: "13 km SSE of Hualien".into(),
            }),
            source: Some(EventSource::auto("20270115070000.00")),
            scope: Some(Scope {
                t0: 970.0,
                t1: 1_150.0,
                channels: vec![Nslc::new("TW", "NACB", "", "BHZ")],
            }),
            arrivals: vec![(
                "TW.NACB".into(),
                ArrivalMark {
                    phase: "P".into(),
                    time: 1_005.0,
                },
            )],
            fallback_1d: true,
            origin_stale: true,
            magnitudes_stale: false,
            magnitude_qualifiers: vec![MagnitudeQualifier::new(
                MagType::Mw,
                Some(qn_pipeline::magnitude::BoundReason::CornerBelowBand),
                false,
            )],
        }
    }

    #[test]
    fn encode_and_decode_round_trip_the_session() {
        let event = event_with(&[(1_004.0, "NACB")], Some(1_000.0), Some(3.2));
        let text = encode(&event, &state()).unwrap();
        assert!(!text.contains("NaN"));
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["format"], "quakeneko.events");
        assert!(doc["session"].is_object());
        assert_eq!(
            doc["session"]["source"],
            serde_json::json!({"kind": "auto", "id": "20270115070000.00"})
        );
        let (back, saved) = decode(&text).unwrap();
        assert_eq!(back.picks, event.picks);
        assert_eq!(back.magnitudes.len(), 2);
        assert_eq!(back.origin.as_ref().unwrap().hypo.time, 1_000.0);
        assert!(back.origin.as_ref().unwrap().rms.is_nan());
        assert_eq!(saved, state());
        // The flags are their own field; the magnitudes stay numbers.
        assert_eq!(
            doc["session"]["magnitude_qualifiers"],
            serde_json::json!([{
                "mag_type": "Mw",
                "lower_bound": true,
                "bound_reason": "corner_below_band",
                "out_of_region": false
            }])
        );
        assert!(doc["events"][0]["magnitudes"][0]["value"].is_number());
        // None are not written; flags that do not parse are none.
        let bare = SavedState {
            magnitude_qualifiers: Vec::new(),
            ..state()
        };
        let text = encode(&event, &bare).unwrap();
        let mut doc: Value = serde_json::from_str(&text).unwrap();
        assert!(doc["session"].get("magnitude_qualifiers").is_none());
        doc["session"]["magnitude_qualifiers"] = serde_json::json!("lower");
        assert_eq!(decode(&doc.to_string()).unwrap().1, bare);
        // The plain reader still reads it.
        let plain = qn_pipeline::event_json::event_from_json(&text).unwrap();
        assert_eq!(plain.picks, event.picks);
    }

    #[test]
    fn the_listed_magnitude_order() {
        let mag = |mag_type: MagType, value: f64| Magnitude {
            mag_type,
            value,
            uncertainty: f64::NAN,
            station_magnitudes: Vec::new(),
        };
        let mut event = event_with(&[], Some(1_000.0), None);
        let listed = |e: &Event| listed_magnitude(e, &[]).map(|(_, t)| t);
        assert_eq!(listed(&event), None);
        event.magnitudes = vec![mag(MagType::MsBb, 5.2), mag(MagType::Mb, 5.4)];
        assert_eq!(listed(&event).as_deref(), Some("mb"));
        event.magnitudes = vec![
            mag(MagType::Mb, 6.2),
            mag(MagType::MbBb, 6.8),
            mag(MagType::MsBb, 7.0),
        ];
        let shallow = event.origin.as_ref().map(|o| o.hypo.depth_km);
        assert!(shallow.is_some_and(|d| d <= 60.0), "{shallow:?}");
        assert_eq!(listed(&event).as_deref(), Some("Ms_BB"));
        if let Some(o) = event.origin.as_mut() {
            o.hypo.depth_km = 300.0;
        }
        assert_eq!(listed(&event).as_deref(), Some("mB_BB"));
        event.magnitudes.push(mag(MagType::Mj, 7.1));
        assert_eq!(listed(&event).as_deref(), Some("Mj"));
        event.magnitudes.push(mag(MagType::ML, f64::NAN));
        assert_eq!(listed(&event).as_deref(), Some("Mj"));
        // ML before Mw; without ML, a saved flag makes Mw a lower bound that
        // gives way to a determined teleseismic scale.
        event.magnitudes = vec![mag(MagType::Mw, 5.9), mag(MagType::ML, 5.6)];
        assert_eq!(listed(&event).as_deref(), Some("ML"));
        event.magnitudes = vec![mag(MagType::Mw, 5.9), mag(MagType::MbBb, 6.4)];
        assert_eq!(listed(&event).as_deref(), Some("Mw"));
        let corner = MagnitudeQualifier::new(
            MagType::Mw,
            Some(qn_pipeline::magnitude::BoundReason::CornerBelowBand),
            false,
        );
        assert_eq!(
            listed_magnitude(&event, &[corner])
                .map(|(_, t)| t)
                .as_deref(),
            Some("mB_BB")
        );
        // A large Mwp from four stations, without ML or Mw: the Mwp.
        let mut mwp = mag(MagType::Mwp, 7.15);
        mwp.station_magnitudes = (0..4)
            .map(|i| qn_core::StationMagnitude {
                station: qn_core::StationId::new("IU", &format!("S{i}")),
                channel: "BHZ".into(),
                mag_type: MagType::Mwp,
                value: 7.15,
                amplitude: f64::NAN,
                period: None,
                distance_km: 5_000.0,
                used: true,
            })
            .collect();
        event.magnitudes = vec![mag(MagType::Mj, 7.51), mwp];
        assert_eq!(listed(&event).as_deref(), Some("Mwp"));
    }

    #[test]
    fn plain_event_files_still_open() {
        let event = event_with(&[(5.0, "NACB")], None, None);
        let text = qn_pipeline::event_json::event_to_json(&event).unwrap();
        let (back, saved) = decode(&text).unwrap();
        assert_eq!(back.picks, event.picks);
        assert_eq!(saved, SavedState::default());
        assert!(decode("{not json").is_err());
    }

    #[test]
    fn a_session_without_a_known_source_reads_as_none() {
        let event = event_with(&[(1_004.0, "NACB")], Some(1_000.0), None);
        // None is not written at all.
        let plain = SavedState {
            source: None,
            ..state()
        };
        let text = encode(&event, &plain).unwrap();
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert!(doc["session"].get("source").is_none());
        assert_eq!(decode(&text).unwrap().1, plain);
        // Another kind, a blank id or no object: no source, and the rest of
        // the session still reads.
        for bad in [
            serde_json::json!({"kind": "catalog", "id": "us1"}),
            serde_json::json!({"kind": "auto", "id": "  "}),
            serde_json::json!({"kind": "auto"}),
            serde_json::json!("20270115070000.00"),
        ] {
            let mut doc: Value = serde_json::from_str(&text).unwrap();
            doc["session"]["source"] = bad.clone();
            let (_, saved) = decode(&doc.to_string()).unwrap();
            assert_eq!(saved, plain, "{bad}");
        }
    }

    #[test]
    fn names_come_from_the_origin_then_the_first_pick() {
        let t = qn_core::time::from_ymdhms(2026, 11, 8, 13, 50, 12.7);
        assert_eq!(file_name(t, "us1"), "20261108T135012Z_us1.json");
        let located = event_with(&[(t + 5.0, "NACB")], Some(t), None);
        assert_eq!(event_time(&located), Some(t));
        let picked = event_with(&[(t + 9.0, "NACB"), (t + 5.0, "SSLB")], None, None);
        assert_eq!(event_time(&picked), Some(t + 5.0));
        assert_eq!(event_time(&Event::default()), None);
    }

    #[test]
    fn a_taken_name_gets_a_suffix() {
        let dir = temp_dir("unused");
        assert_eq!(unused_name(&dir, "a.json"), "a.json");
        std::fs::write(dir.join("a.json"), "{}").unwrap();
        assert_eq!(unused_name(&dir, "a.json"), "a_2.json");
        std::fs::write(dir.join("a_2.json"), "{}").unwrap();
        assert_eq!(unused_name(&dir, "a.json"), "a_3.json");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_plain_file_names_inside_the_folder_resolve() {
        let dir = temp_dir("resolve");
        assert_eq!(resolve(&dir, "a.json").unwrap(), dir.join("a.json"));
        for bad in [
            "../a.json",
            "sub/a.json",
            "/etc/passwd",
            "..",
            ".",
            "",
            ".hidden.json",
            "a.txt",
            "a\\..\\b.json",
            "a\0.json",
        ] {
            assert!(resolve(&dir, bad).is_err(), "{bad:?}");
        }
        #[cfg(unix)]
        {
            let outside = temp_dir("outside");
            std::fs::write(outside.join("x.json"), "{}").unwrap();
            std::os::unix::fs::symlink(outside.join("x.json"), dir.join("link.json")).unwrap();
            assert!(resolve(&dir, "link.json").is_err());
            std::fs::remove_dir_all(&outside).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_listing_is_newest_first_and_skips_broken_files() {
        let dir = temp_dir("list");
        let old = event_with(&[(100.0, "NACB")], None, None);
        let new = event_with(&[(500.0, "NACB"), (505.0, "SSLB")], Some(495.0), Some(3.1));
        write_atomic(
            &dir.join("old.json"),
            &encode(&old, &SavedState::default()).unwrap(),
        )
        .unwrap();
        write_atomic(&dir.join("new.json"), &encode(&new, &state()).unwrap()).unwrap();
        write_atomic(
            &dir.join("empty.json"),
            &encode(&Event::default(), &SavedState::default()).unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("broken.json"), "{").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(
            !dir.join("new.tmp").exists(),
            "the temporary file is renamed"
        );
        let (items, problems) = list(&dir);
        let paths: Vec<&str> = items.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(paths, ["new.json", "old.json", "empty.json"]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("broken.json"));
        let first = &items[0];
        assert_eq!(first.name, "13 km SSE of Hualien");
        assert_eq!(first.time, Some(495.0));
        assert_eq!(first.magnitude, Some(3.1), "ML before Mw");
        assert_eq!(first.mag_type.as_deref(), Some("ML"));
        assert_eq!(first.n_picks, 2);
        assert!(first.located);
        assert_eq!((first.lat, first.lon), (Some(23.0), Some(121.0)));
        assert_eq!(
            first.source,
            Some(EventSource::auto("20270115070000.00")),
            "the event it was reviewed from"
        );
        assert_eq!(items[1].name, "old");
        assert_eq!(items[1].magnitude, None);
        assert!(!items[1].located);
        assert_eq!((items[1].lat, items[1].lon), (None, None));
        assert_eq!(items[1].source, None);
        assert_eq!(items[2].time, None);
        let (none, none_problems) = list(&dir.join("missing"));
        assert!(none.is_empty() && none_problems.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_formats_serialize_as_the_page_sends_them() {
        for (text, format, ext) in [
            ("\"hypo71\"", ExportFormat::Hypo71, "hypo71"),
            ("\"quakeml\"", ExportFormat::Quakeml, "xml"),
            ("\"json\"", ExportFormat::Json, "json"),
        ] {
            let parsed: ExportFormat = serde_json::from_str(text).unwrap();
            assert_eq!(parsed, format);
            assert_eq!(format.extension(), ext);
            assert_eq!(format!("\"{}\"", format.name()), text);
        }
    }
}
