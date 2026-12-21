//! The messages posted for each automatic event, kept in the automatic
//! events' folder as `discord-messages.json`, so after a restart a later
//! report can still edit them, or withdraw them. Webhooks are named by
//! their id only: the file holds no token.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use qn_core::Epoch;
use serde::{Deserialize, Serialize};

use super::embed::ReportSnapshot;

/// The ledger's file name, in `<events>/auto`.
pub(crate) const LEDGER_FILE: &str = "discord-messages.json";
const LEDGER_VERSION: u32 = 1;
/// Events whose last report is this much older than the newest one are
/// dropped: the monitor keeps 7 days.
const KEEP_S: f64 = 7.0 * 86_400.0;

/// One posted message and the report it shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PostedMessage {
    pub id: String,
    pub snapshot: ReportSnapshot,
    /// Restyled as withdrawn ([`super::embed::Style::Voided`]) since.
    #[serde(default)]
    pub voided: bool,
}

/// What one webhook has of one event.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Thread {
    /// Oldest first. In `edit` mode, the last one is the one edited.
    pub messages: Vec<PostedMessage>,
    /// [`ReportSnapshot::content_key`] of the last report posted.
    pub last_key: Option<String>,
}

impl Thread {
    fn newest(&self) -> Epoch {
        self.messages
            .iter()
            .map(|m| m.snapshot.reported_at)
            .fold(f64::NEG_INFINITY, f64::max)
    }
}

/// Event id → webhook id → its messages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct LedgerData {
    pub version: u32,
    pub events: BTreeMap<String, BTreeMap<String, Thread>>,
}

impl LedgerData {
    /// `(webhook id, event id)` of every event a webhook has a message of.
    pub(crate) fn posted_pairs(&self) -> Vec<(String, String)> {
        self.events
            .iter()
            .flat_map(|(event, hooks)| {
                hooks
                    .iter()
                    .filter(|(_, t)| !t.messages.is_empty())
                    .map(move |(hook, _)| (hook.clone(), event.clone()))
            })
            .collect()
    }

    /// Drops the events whose last report is over 7 days older than the
    /// newest report held, and the empty entries.
    pub(crate) fn prune(&mut self) {
        let newest = self
            .events
            .values()
            .flat_map(BTreeMap::values)
            .map(Thread::newest)
            .fold(f64::NEG_INFINITY, f64::max);
        for hooks in self.events.values_mut() {
            hooks.retain(|_, t| !t.messages.is_empty() && t.newest() >= newest - KEEP_S);
        }
        self.events.retain(|_, hooks| !hooks.is_empty());
    }
}

/// The ledger file.
#[derive(Clone, Debug)]
pub(crate) struct Ledger {
    path: PathBuf,
}

impl Ledger {
    /// The ledger of the automatic events in `dir`, and what it holds: empty
    /// when there is no file. A file that cannot be read is ignored (the
    /// next save replaces it) and the reason returned.
    pub(crate) fn open(dir: &Path) -> (Ledger, LedgerData, Option<String>) {
        let ledger = Ledger {
            path: dir.join(LEDGER_FILE),
        };
        let data = match std::fs::read(&ledger.path) {
            Ok(bytes) => match serde_json::from_slice::<LedgerData>(&bytes) {
                Ok(mut data) => {
                    data.prune();
                    data
                }
                Err(err) => {
                    return (
                        ledger,
                        LedgerData::default(),
                        Some(format!("discord: the message ledger cannot be read: {err}")),
                    );
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => LedgerData::default(),
            Err(err) => {
                return (
                    ledger,
                    LedgerData::default(),
                    Some(format!("discord: the message ledger cannot be read: {err}")),
                );
            }
        };
        (ledger, data, None)
    }

    /// Writes `data` (pruned first): to a temporary file, then renamed over
    /// the ledger.
    pub(crate) fn save(&self, data: &mut LedgerData) -> Result<(), String> {
        data.prune();
        data.version = LEDGER_VERSION;
        let text = serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::embed::tests::{T0, snapshot};
    use qn_pipeline::realtime::ReportKind;

    fn thread(at: Epoch) -> Thread {
        let mut s = snapshot(ReportKind::Initial, 1, 4.0);
        s.reported_at = at;
        Thread {
            messages: vec![PostedMessage {
                id: "1".into(),
                snapshot: s,
                voided: false,
            }],
            last_key: Some("k".into()),
        }
    }

    #[test]
    fn a_saved_ledger_reads_back_without_old_events() {
        let dir = std::env::temp_dir().join(format!(
            "qn-discord-ledger-{}-{}",
            std::process::id(),
            T0 as u64
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (ledger, mut data, problem) = Ledger::open(&dir);
        assert!(problem.is_none());
        assert!(data.events.is_empty());
        data.events
            .entry("new".into())
            .or_default()
            .insert("100".into(), thread(T0));
        data.events
            .entry("old".into())
            .or_default()
            .insert("100".into(), thread(T0 - 8.0 * 86_400.0));
        data.events
            .entry("empty".into())
            .or_default()
            .insert("100".into(), Thread::default());
        ledger.save(&mut data).expect("save");
        let (_, back, problem) = Ledger::open(&dir);
        assert!(problem.is_none());
        assert_eq!(back.events.keys().collect::<Vec<_>>(), ["new"]);
        assert_eq!(back.posted_pairs(), [("100".to_owned(), "new".to_owned())]);
        assert_eq!(back, data);

        std::fs::write(dir.join(LEDGER_FILE), b"{not json").expect("write");
        let (_, data, problem) = Ledger::open(&dir);
        assert!(data.events.is_empty());
        assert!(problem.is_some_and(|p| p.contains("ledger")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
