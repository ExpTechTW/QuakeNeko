//! The review hand-off (docs/DESIGN.md, "Review hand-off"): the event a manual
//! window, the review desk, is asked to review, and the window that gets it.
//!
//! `open_manual_window{event}` names the event; an open review desk without
//! unsaved changes is focused and handed it (a `review` notice to that window
//! only), otherwise a new window opens with it in its init params. The page
//! builds the data scope from the reference (`src/state/review.ts`).

use serde::Serialize;
use serde_json::{Value, json};

/// The most stations one reference may name.
const MAX_STATIONS: usize = 2000;
/// The longest id or file name a reference may carry.
const MAX_ID_LEN: usize = 512;

/// Where the event comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EventKind {
    /// An automatic event of the live monitor: `id` is its id.
    Auto,
    /// A catalogue earthquake: `id` is its catalogue id.
    Catalog,
    /// A saved event: `id` is its file name in the event folder, what
    /// `open_event` takes.
    Saved,
}

/// The event a review desk is asked to review. Mirrors `ReviewRef` in
/// `apps/desktop/src/engine/client.ts`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct EventRef {
    pub(crate) kind: EventKind,
    pub(crate) id: String,
    /// Origin time (epoch seconds), when known.
    pub(crate) time: Option<f64>,
    /// `NET.STA` of the event's picks, in first-seen order, without
    /// duplicates; empty when unknown.
    pub(crate) stations: Vec<String>,
}

impl EventRef {
    /// Reads a reference the page sent. Anything malformed is refused with
    /// what was wrong: the page builds these itself.
    pub(crate) fn parse(raw: &Value) -> Result<Self, String> {
        let Some(obj) = raw.as_object() else {
            return Err("event reference: not an object".into());
        };
        let kind = match obj.get("kind").and_then(Value::as_str) {
            Some("auto") => EventKind::Auto,
            Some("catalog") => EventKind::Catalog,
            Some("saved") => EventKind::Saved,
            other => {
                return Err(format!("event reference: unknown kind {other:?}"));
            }
        };
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if id.is_empty() {
            return Err("event reference: no id".into());
        }
        if id.len() > MAX_ID_LEN || id.chars().any(char::is_control) {
            return Err(format!("event reference: bad id {id:?}"));
        }
        // `open_event` takes a file name inside the event folder.
        if kind == EventKind::Saved && id.contains(['/', '\\']) {
            return Err(format!(
                "event reference: {id:?} is not a file name in the event folder"
            ));
        }
        let time = match obj.get("time") {
            None | Some(Value::Null) => None,
            Some(value) => match value.as_f64() {
                Some(t) if t.is_finite() => Some(t),
                _ => return Err(format!("event reference: bad time {value}")),
            },
        };
        let stations = match obj.get("stations") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => stations(items)?,
            Some(other) => {
                return Err(format!("event reference: bad stations {other}"));
            }
        };
        Ok(Self {
            kind,
            id: id.to_string(),
            time,
            stations,
        })
    }

    /// The `review` notice that hands this reference to an open window.
    pub(crate) fn notice(&self) -> Value {
        json!({ "type": "review", "event": self })
    }
}

/// `NET.STA` codes, trimmed, without duplicates, in order.
fn stations(items: &[Value]) -> Result<Vec<String>, String> {
    if items.len() > MAX_STATIONS {
        return Err(format!(
            "event reference: {} stations, at most {MAX_STATIONS}",
            items.len()
        ));
    }
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let code = item.as_str().map(str::trim).unwrap_or_default();
        if !is_station_code(code) {
            return Err(format!("event reference: bad station {item}"));
        }
        if !out.iter().any(|seen| seen == code) {
            out.push(code.to_string());
        }
    }
    Ok(out)
}

/// `NET.STA`: two non-empty parts without blanks, wildcards or the history
/// key's `|`.
fn is_station_code(code: &str) -> bool {
    let Some((net, sta)) = code.split_once('.') else {
        return false;
    };
    let part = |p: &str| {
        !p.is_empty()
            && p.len() <= 16
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    part(net) && part(sta)
}

/// Whether a manual window's workspace has unsaved changes, from its
/// latest `event` notice: the current event or any other workspace event is
/// dirty. No notice yet means nothing was edited.
pub(crate) fn workspace_dirty(event_notice: Option<&Value>) -> bool {
    let Some(view) = event_notice.map(|notice| &notice["event"]) else {
        return false;
    };
    view["dirty"].as_bool().unwrap_or(false)
        || view["events"]
            .as_array()
            .is_some_and(|events| events.iter().any(|e| e["dirty"].as_bool() == Some(true)))
}

/// Where `open_manual_window` goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeskChoice {
    /// Focus this open window and hand it the reference.
    Reuse(String),
    /// Open a new window.
    Open,
}

/// The number in a `manual-<n>` label.
fn desk_number(label: &str) -> Option<u64> {
    label.strip_prefix("manual-")?.parse().ok()
}

/// The decision of `open_manual_window`, without windows. `open` lists the
/// manual windows open now, each with whether its workspace has unsaved
/// changes ([`workspace_dirty`]), in any order.
///
/// - Without an event (the top bar's plain open, a time range): a new
///   window, as before.
/// - With one: the newest open window without unsaved changes, so an open
///   review desk is focused rather than doubled; when every open window
///   has unsaved changes, or none is open, a new one.
pub(crate) fn choose_desk(has_event: bool, open: &[(String, bool)]) -> DeskChoice {
    if !has_event {
        return DeskChoice::Open;
    }
    open.iter()
        .filter(|(_, dirty)| !dirty)
        .filter_map(|(label, _)| desk_number(label).map(|n| (n, label)))
        .max_by_key(|(n, _)| *n)
        .map_or(DeskChoice::Open, |(_, label)| {
            DeskChoice::Reuse(label.clone())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desks(list: &[(&str, bool)]) -> Vec<(String, bool)> {
        list.iter().map(|(l, d)| ((*l).to_string(), *d)).collect()
    }

    #[test]
    fn parses_each_kind_with_time_and_stations() {
        let auto = EventRef::parse(&json!({
            "kind": "auto",
            "id": " qn-a ",
            "time": 1_709_164_800.5,
            "stations": ["TW.NACB", " TW.SSLB", "TW.NACB"],
        }))
        .expect("auto");
        assert_eq!(
            auto,
            EventRef {
                kind: EventKind::Auto,
                id: "qn-a".into(),
                time: Some(1_709_164_800.5),
                stations: vec!["TW.NACB".into(), "TW.SSLB".into()],
            }
        );

        let catalog =
            EventRef::parse(&json!({"kind": "catalog", "id": "us7000abcd"})).expect("catalog");
        assert_eq!(catalog.kind, EventKind::Catalog);
        assert_eq!(catalog.time, None);
        assert!(catalog.stations.is_empty());

        let saved = EventRef::parse(&json!({
            "kind": "saved",
            "id": "20240229T000001Z_early.json",
            "time": null,
            "stations": null,
        }))
        .expect("saved");
        assert_eq!(saved.kind, EventKind::Saved);
        assert_eq!(saved.id, "20240229T000001Z_early.json");
    }

    #[test]
    fn refuses_malformed_references() {
        for raw in [
            json!(null),
            json!("qn-a"),
            json!({"id": "qn-a"}),
            json!({"kind": "monitor", "id": "qn-a"}),
            json!({"kind": "auto"}),
            json!({"kind": "auto", "id": "   "}),
            json!({"kind": "auto", "id": 7}),
            json!({"kind": "auto", "id": "a\u{0}b"}),
            json!({"kind": "auto", "id": "qn-a", "time": "now"}),
            json!({"kind": "auto", "id": "qn-a", "stations": "TW.NACB"}),
            json!({"kind": "auto", "id": "qn-a", "stations": ["NACB"]}),
            json!({"kind": "auto", "id": "qn-a", "stations": ["TW.NACB..BHZ"]}),
            json!({"kind": "auto", "id": "qn-a", "stations": ["TW.*"]}),
            json!({"kind": "auto", "id": "qn-a", "stations": ["src|TW.NACB"]}),
            json!({"kind": "auto", "id": "qn-a", "stations": [7]}),
            json!({"kind": "saved", "id": "../other/x.json"}),
            json!({"kind": "saved", "id": "sub\\x.json"}),
        ] {
            assert!(EventRef::parse(&raw).is_err(), "{raw}");
        }
        let too_many: Vec<String> = (0..=MAX_STATIONS).map(|n| format!("TW.S{n}")).collect();
        assert!(
            EventRef::parse(&json!({"kind": "auto", "id": "a", "stations": too_many})).is_err()
        );
    }

    #[test]
    fn the_notice_carries_the_reference_as_the_page_reads_it() {
        let reference = EventRef {
            kind: EventKind::Catalog,
            id: "early".into(),
            time: Some(10.0),
            stations: vec!["TW.NACB".into()],
        };
        assert_eq!(
            reference.notice(),
            json!({
                "type": "review",
                "event": {
                    "kind": "catalog",
                    "id": "early",
                    "time": 10.0,
                    "stations": ["TW.NACB"],
                },
            })
        );
        // What it sends parses back to itself.
        assert_eq!(
            EventRef::parse(&reference.notice()["event"]).expect("round trip"),
            reference
        );
    }

    #[test]
    fn a_workspace_is_dirty_when_any_of_its_events_is() {
        assert!(!workspace_dirty(None));
        let clean = json!({"type": "event", "event": {
            "dirty": false,
            "events": [{"id": "e1", "dirty": false}],
        }});
        assert!(!workspace_dirty(Some(&clean)));
        let current = json!({"type": "event", "event": {"dirty": true, "events": []}});
        assert!(workspace_dirty(Some(&current)));
        let other = json!({"type": "event", "event": {
            "dirty": false,
            "events": [{"id": "e1", "dirty": false}, {"id": "e2", "dirty": true}],
        }});
        assert!(workspace_dirty(Some(&other)));
    }

    #[test]
    fn a_plain_open_always_opens_a_new_window() {
        assert_eq!(choose_desk(false, &[]), DeskChoice::Open);
        assert_eq!(
            choose_desk(false, &desks(&[("manual-1", false)])),
            DeskChoice::Open
        );
    }

    #[test]
    fn an_event_goes_to_the_newest_open_window_without_unsaved_changes() {
        assert_eq!(choose_desk(true, &[]), DeskChoice::Open);
        assert_eq!(
            choose_desk(true, &desks(&[("manual-1", false)])),
            DeskChoice::Reuse("manual-1".into())
        );
        assert_eq!(
            choose_desk(true, &desks(&[("manual-1", true)])),
            DeskChoice::Open
        );
        // Newest by number, not by label text or list order.
        assert_eq!(
            choose_desk(
                true,
                &desks(&[
                    ("manual-10", false),
                    ("manual-2", false),
                    ("manual-9", true)
                ])
            ),
            DeskChoice::Reuse("manual-10".into())
        );
        assert_eq!(
            choose_desk(
                true,
                &desks(&[("manual-3", true), ("manual-1", false), ("manual-2", true)])
            ),
            DeskChoice::Reuse("manual-1".into())
        );
        // Only manual windows are review desks.
        assert_eq!(
            choose_desk(true, &desks(&[("main", false), ("helicorder-1", false)])),
            DeskChoice::Open
        );
    }
}
