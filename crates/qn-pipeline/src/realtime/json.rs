//! Automatic event files: an [`crate::event_json`] document of one event
//! with the monitor's fields beside it.
//!
//! ```json
//! {"format": "quakeneko.events", "version": 1, "generator": "qn-pipeline 0.1.0",
//!  "monitor": {"status": "open", "revision": 3, "created_at": 1790000000.0, "updated_at": 1790000045.0},
//!  "events": [ { "id": "20260928182045.23", "picks": [ … ], "origin": { … }, … } ]}
//! ```
//!
//! The event's `id` is the monitor's. Any reader of event files
//! ([`crate::event_json::event_from_json`]) opens it as a plain event.

use qn_core::{Epoch, Event};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AutoEvent, EventStatus, RevisionRecord};
use crate::error::{PipelineError, Result};
use crate::event_json::{EVENT_FORMAT, EVENT_VERSION, event_from_value};

/// The document field holding the monitor's fields.
pub const MONITOR_FIELD: &str = "monitor";

#[derive(Serialize, Deserialize)]
struct MonitorFields {
    status: EventStatus,
    revision: u32,
    created_at: Epoch,
    updated_at: Epoch,
    #[serde(default)]
    revisions: Vec<RevisionRecord>,
}

#[derive(Serialize)]
struct DocOut<'a> {
    format: &'a str,
    version: u32,
    generator: String,
    monitor: MonitorFields,
    events: [&'a Event; 1],
}

/// Writes an automatic event as an event document with its monitor fields
/// (pretty-printed). The event is written under the automatic event's id.
pub fn auto_event_json(e: &AutoEvent) -> Result<String> {
    let mut event = e.event.clone();
    event.id = e.id.clone();
    Ok(serde_json::to_string_pretty(&DocOut {
        format: EVENT_FORMAT,
        version: EVENT_VERSION,
        generator: format!("qn-pipeline {}", env!("CARGO_PKG_VERSION")),
        monitor: MonitorFields {
            status: e.status,
            revision: e.revision,
            created_at: e.created_at,
            updated_at: e.updated_at,
            revisions: e.revisions.clone(),
        },
        events: [&event],
    })?)
}

/// Reads what [`auto_event_json`] writes. Errors on anything
/// [`event_from_json`](crate::event_json::event_from_json) refuses, on a document without exactly one event, and
/// on missing or malformed monitor fields.
pub fn parse_auto_event_json(text: &str) -> Result<AutoEvent> {
    let v: Value = serde_json::from_str(text)?;
    let m = v.get(MONITOR_FIELD).ok_or_else(|| {
        PipelineError::Format(format!(
            "no {MONITOR_FIELD:?} fields: not an automatic event"
        ))
    })?;
    let m = MonitorFields::deserialize(m)?;
    let event = event_from_value(&v)?;
    Ok(AutoEvent {
        id: event.id.clone(),
        status: m.status,
        revision: m.revision,
        created_at: m.created_at,
        updated_at: m.updated_at,
        event,
        revisions: m.revisions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_json::{event_from_json, event_to_json};
    use qn_core::{Detection, Hypocenter, Nslc, Origin, Phase, Pick, SilentStation};

    fn auto() -> AutoEvent {
        let t0 = 1_790_000_000.123_456_7;
        let mut p = Pick::manual(Nslc::new("TW", "HWA", "00", "HHZ"), Phase::P, t0 + 5.25);
        p.probability = Some(0.87);
        p.uncertainty = f64::NAN;
        AutoEvent {
            id: "20260928182045.23-2".into(),
            status: EventStatus::Withdrawn,
            revision: 7,
            created_at: t0 + 30.0,
            updated_at: t0 + 75.000_001,
            revisions: Vec::new(),
            event: Event {
                id: "stale".into(),
                picks: vec![p],
                origin: Some(Origin {
                    hypo: Hypocenter {
                        time: t0,
                        lat: 23.743_412_345,
                        lon: 121.807_8,
                        depth_km: 17.3,
                    },
                    rms: 0.21,
                    erh_km: f64::NAN,
                    ..Default::default()
                }),
                magnitudes: Vec::new(),
                cmt: None,
                comment: String::new(),
                detection: None,
            },
        }
    }

    #[test]
    fn round_trip() {
        let a = auto();
        let text = auto_event_json(&a).unwrap();
        assert!(text.contains("\"monitor\""));
        assert!(text.contains("\"status\": \"withdrawn\""));
        let b = parse_auto_event_json(&text).unwrap();
        assert_eq!(b.id, a.id);
        assert_eq!(b.event.id, a.id, "written under the monitor's id");
        assert_eq!((b.status, b.revision), (a.status, a.revision));
        assert_eq!(b.created_at.to_bits(), a.created_at.to_bits());
        assert_eq!(b.updated_at.to_bits(), a.updated_at.to_bits());
        assert!(b.event.picks[0].uncertainty.is_nan());
        assert!(b.event.origin.as_ref().unwrap().erh_km.is_nan());
        // Bit-exact: writing it again gives the same text.
        assert_eq!(auto_event_json(&b).unwrap(), text);
        // A plain event reader opens it as the event.
        let plain = event_from_json(&text).unwrap();
        assert_eq!(plain.id, a.id);
        assert_eq!(plain.picks.len(), 1);
        // Every status.
        for s in [
            EventStatus::Open,
            EventStatus::Final,
            EventStatus::Withdrawn,
        ] {
            let e = AutoEvent {
                status: s,
                ..a.clone()
            };
            assert_eq!(
                parse_auto_event_json(&auto_event_json(&e).unwrap())
                    .unwrap()
                    .status,
                s
            );
        }
    }

    /// The monitor's files carry the likelihood's verdict bit-exactly; files
    /// written before it read back without one.
    #[test]
    fn detection_round_trips() {
        let mut a = auto();
        a.event.detection = Some(Detection {
            llr: 8.765_432_1,
            magnitude: Some(2.62),
            silent: vec![SilentStation {
                station: "TW.KMNB".into(),
                pdet: 0.004_5,
            }],
        });
        let text = auto_event_json(&a).unwrap();
        assert!(text.contains("\"detection\""));
        let b = parse_auto_event_json(&text).unwrap();
        assert_eq!(b.event.detection, a.event.detection);
        assert_eq!(auto_event_json(&b).unwrap(), text);
        let old = auto_event_json(&auto()).unwrap();
        assert!(!old.contains("detection"));
        assert_eq!(parse_auto_event_json(&old).unwrap().event.detection, None);
    }

    #[test]
    fn refuses_other_documents() {
        let a = auto();
        // A plain event document has no monitor fields.
        let plain = event_to_json(&a.event).unwrap();
        assert!(matches!(
            parse_auto_event_json(&plain),
            Err(PipelineError::Format(_))
        ));
        let text = auto_event_json(&a).unwrap();
        // Another status word, a missing field, another format, bad JSON.
        let bad = text.replace("\"withdrawn\"", "\"maybe\"");
        assert!(parse_auto_event_json(&bad).is_err());
        let bad = text.replace("\"revision\": 7,", "");
        assert!(parse_auto_event_json(&bad).is_err());
        let bad = text.replace("quakeneko.events", "other");
        assert!(matches!(
            parse_auto_event_json(&bad),
            Err(PipelineError::Format(_))
        ));
        assert!(matches!(
            parse_auto_event_json("{"),
            Err(PipelineError::Json(_))
        ));
        // The messages, as of 2026-12-15.
        let msg = |t: &str| parse_auto_event_json(t).unwrap_err().to_string();
        let msgs = [
            msg(&plain),
            msg(&text.replace("\"withdrawn\"", "\"maybe\"")),
            msg(&text.replace("\"revision\": 7,", "")),
            msg(&text.replace("quakeneko.events", "other")),
            msg(&text.replace("\"version\": 1", "\"version\": 99")),
            msg("{"),
            msg("[1, 2]"),
        ];
        assert_eq!(
            msgs,
            [
                "unsupported document: no \"monitor\" fields: not an automatic event",
                "JSON: unknown variant `maybe`, expected one of `open`, `final`, `withdrawn`",
                "JSON: missing field `revision`",
                "unsupported document: format \"other\", expected \"quakeneko.events\"",
                "unsupported document: version 99 is newer than 1",
                "JSON: EOF while parsing an object at line 1 column 1",
                "unsupported document: no \"monitor\" fields: not an automatic event",
            ],
            "{msgs:#?}"
        );
    }
}
