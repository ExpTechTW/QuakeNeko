//! The `responses` section of the settings archive (docs/SETTINGS_FORMAT.md
//! 4.14, docs/STATE.md, "Responses"): table-backed export, preview and import over
//! `response_epochs`, with the `origin` rule.
//!
//! - **Export** writes the `user` epochs, and the `fdsn` ones only with
//!   [`ExportOptions::include_downloaded`].
//! - **merge** (the default): per `(nslc, start)` the file's epoch replaces
//!   the local one; other local epochs stay.
//! - **overwrite**: every local epoch whose `origin` appears in the file is
//!   deleted, then the file's epochs are inserted. A file without `fdsn`
//!   epochs therefore keeps the local downloaded ones.
//! - In both, a file's `fdsn` epoch never replaces a local `user` epoch
//!   that is still there (merge, or overwrite of a file without `user`
//!   epochs): a download can be fetched again, an import cannot. This is
//!   the rule the FDSN cache follows too.
//!
//! The `epoch` object (the stored `RespEpoch`) is authoritative: the row's
//! key, format, source file and derived columns come from it. The file's
//! `nslc`, `start` and `end` are a readable index and must agree with it.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, SecondsFormat};
use qn_dsp::RespEpoch;
use qn_store::{
    ExportOptions, ImportCounts, ImportMode, Problem, ProblemCode, SectionCodec, SectionDiff,
    SectionError, SectionPreview, StoreError, WriteTx,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::store::{EpochRow, RESPONSES_TABLE, ResponseOrigin, write_row};
use super::{epoch_to_ms, now_unix_s};
use crate::backup::SectionSummary;
use crate::config::{nslc_from_text, nslc_text};

/// The archive section name.
pub const RESPONSES_SECTION: &str = "responses";
/// The section's data schema.
pub const RESPONSES_SCHEMA: u32 = 1;

const MODES: &[ImportMode] = &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

/// The codec of the `responses` section.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResponsesCodec;

/// The one codec value, for the archive's codec list.
pub static RESPONSES_CODEC: ResponsesCodec = ResponsesCodec;

/// `data` of the section.
#[derive(Debug, Default, Serialize, Deserialize)]
struct SectionDoc {
    /// True when the exporter included `fdsn` epochs.
    #[serde(default)]
    include_downloaded: bool,
    #[serde(default)]
    epochs: Vec<EpochDoc>,
}

/// One epoch of the section.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EpochDoc {
    nslc: String,
    start: String,
    end: Option<String>,
    origin: ResponseOrigin,
    #[serde(default)]
    format: String,
    #[serde(default)]
    source_file: String,
    #[serde(default)]
    sensitivity: Option<f64>,
    #[serde(default)]
    input_units: String,
    #[serde(default)]
    stage_count: i64,
    epoch: Value,
}

/// An incoming epoch, checked and ready to store.
struct Incoming {
    row: EpochRow,
    origin: ResponseOrigin,
}

/// What is stored under one key.
struct Local {
    origin: Option<ResponseOrigin>,
    end_ms: Option<i64>,
    epoch: Value,
}

type Key = (String, String, String, String, i64);

fn key_of(row: &EpochRow) -> Key {
    (
        row.net.clone(),
        row.sta.clone(),
        row.loc.clone(),
        row.cha.clone(),
        row.start_ms,
    )
}

/// RFC 3339 in UTC: whole seconds when the time has no milliseconds.
fn rfc3339(epoch_s: f64) -> String {
    let ms = epoch_to_ms(epoch_s);
    match DateTime::from_timestamp_millis(ms) {
        Some(t) if ms % 1000 == 0 => t.to_rfc3339_opts(SecondsFormat::Secs, true),
        Some(t) => t.to_rfc3339_opts(SecondsFormat::Millis, true),
        None => format!("{epoch_s}"),
    }
}

fn parse_rfc3339(raw: &str) -> Option<f64> {
    let t = DateTime::parse_from_rfc3339(raw.trim()).ok()?;
    Some(t.timestamp_millis() as f64 / 1000.0)
}

/// Two times one index entry and its epoch may differ by: the format asks
/// for second precision only.
const TIME_SLACK_S: f64 = 1.0;

fn invalid(path: String, message: impl Into<String>) -> Problem {
    Problem::new(ProblemCode::InvalidValue, message)
        .with_section(RESPONSES_SECTION)
        .at(path)
}

/// Parse and check `data`: every epoch, or the problems.
fn check(data: &Value) -> Result<(SectionDoc, Vec<Incoming>), Vec<Problem>> {
    if !data.is_object() {
        return Err(vec![
            Problem::new(ProblemCode::InvalidSection, "data must be an object")
                .with_section(RESPONSES_SECTION),
        ]);
    }
    let doc: SectionDoc = serde_json::from_value(data.clone()).map_err(|e| {
        vec![Problem::new(ProblemCode::InvalidValue, e.to_string()).with_section(RESPONSES_SECTION)]
    })?;
    let mut problems = Vec::new();
    let mut out = Vec::with_capacity(doc.epochs.len());
    let mut seen: HashMap<Key, usize> = HashMap::new();
    for (i, e) in doc.epochs.iter().enumerate() {
        let at = |field: &str| format!("epochs[{i}].{field}");
        let Some(nslc) = nslc_from_text(&e.nslc) else {
            problems.push(invalid(
                at("nslc"),
                format!("{:?} is not NET.STA.LOC.CHA", e.nslc),
            ));
            continue;
        };
        let Some(start) = parse_rfc3339(&e.start) else {
            problems.push(invalid(
                at("start"),
                format!("{:?} is not an RFC 3339 time", e.start),
            ));
            continue;
        };
        let end = match e.end.as_deref() {
            None => None,
            Some(raw) => match parse_rfc3339(raw) {
                Some(t) => Some(t),
                None => {
                    problems.push(invalid(
                        at("end"),
                        format!("{raw:?} is not an RFC 3339 time"),
                    ));
                    continue;
                }
            },
        };
        let epoch: RespEpoch = match serde_json::from_value(e.epoch.clone()) {
            Ok(epoch) => epoch,
            Err(err) => {
                problems.push(invalid(at("epoch"), format!("not a response epoch: {err}")));
                continue;
            }
        };
        if !epoch.start.is_finite() || epoch.end.is_some_and(|t| !t.is_finite()) {
            problems.push(invalid(at("epoch"), "the epoch's times must be finite"));
            continue;
        }
        let row = match EpochRow::from_epoch(epoch) {
            Ok(row) => row,
            Err(err) => {
                problems.push(invalid(at("epoch"), err.to_string()));
                continue;
            }
        };
        let codes = nslc_text(&qn_core::Nslc::new(&row.net, &row.sta, &row.loc, &row.cha));
        if codes != nslc_text(&nslc) {
            problems.push(invalid(
                at("nslc"),
                format!("{} does not match the epoch's {codes}", e.nslc),
            ));
            continue;
        }
        if (row.start_s - start).abs() >= TIME_SLACK_S {
            problems.push(invalid(
                at("start"),
                format!("{} does not match the epoch's start", e.start),
            ));
            continue;
        }
        match (row.end_s, end) {
            (None, None) => {}
            (Some(a), Some(b)) if (a - b).abs() < TIME_SLACK_S => {}
            _ => {
                problems.push(invalid(at("end"), "does not match the epoch's end"));
                continue;
            }
        }
        if let Some(first) = seen.insert(key_of(&row), i) {
            problems.push(
                Problem::new(
                    ProblemCode::DuplicateKey,
                    format!("the same channel and start as epochs[{first}]"),
                )
                .with_section(RESPONSES_SECTION)
                .at(at("start")),
            );
            continue;
        }
        out.push(Incoming {
            row,
            origin: e.origin,
        });
    }
    if problems.is_empty() {
        Ok((doc, out))
    } else {
        Err(problems)
    }
}

fn local_row(conn: &Connection, key: &Key) -> Result<Option<Local>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT origin, end_ms, epoch_json FROM response_epochs \
         WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5",
    )?;
    let row = stmt
        .query_row(params![key.0, key.1, key.2, key.3, key.4], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    Ok(row.map(|(origin, end_ms, json)| Local {
        origin: ResponseOrigin::parse(&origin),
        end_ms,
        epoch: serde_json::from_str(&json).unwrap_or(Value::Null),
    }))
}

/// The origins `mode` deletes before it inserts: overwrite deletes every
/// origin the file has, merge none.
fn deleted_origins(incoming: &[Incoming], mode: ImportMode) -> BTreeSet<ResponseOrigin> {
    if mode == ImportMode::Overwrite {
        incoming.iter().map(|e| e.origin).collect()
    } else {
        BTreeSet::new()
    }
}

/// A file's `fdsn` epoch keeps out of a local `user` epoch that the import
/// does not delete.
fn keeps_local(
    incoming: ResponseOrigin,
    local: Option<ResponseOrigin>,
    deleted: &BTreeSet<ResponseOrigin>,
) -> bool {
    incoming == ResponseOrigin::Fdsn
        && local == Some(ResponseOrigin::User)
        && !deleted.contains(&ResponseOrigin::User)
}

/// The counts of importing `incoming` with `mode`, against `conn` as it is.
fn counts(
    conn: &Connection,
    incoming: &[Incoming],
    mode: ImportMode,
) -> Result<ImportCounts, StoreError> {
    let mut counts = ImportCounts::default();
    let deleted = deleted_origins(incoming, mode);
    // Local epochs that overwrite deletes and the file puts back.
    let mut kept_by_file = 0usize;
    for e in incoming {
        let key = key_of(&e.row);
        match local_row(conn, &key)? {
            None => counts.added += 1,
            Some(local) => {
                if local.origin.is_some_and(|o| deleted.contains(&o)) {
                    kept_by_file += 1;
                }
                let epoch: Value = serde_json::from_str(&e.row.epoch_json).unwrap_or(Value::Null);
                let same = local.origin == Some(e.origin)
                    && local.end_ms == e.row.end_ms
                    && local.epoch == epoch;
                if same || keeps_local(e.origin, local.origin, &deleted) {
                    counts.unchanged += 1;
                } else {
                    counts.changed += 1;
                }
            }
        }
    }
    let mut removed = 0usize;
    for origin in &deleted {
        let n: i64 = conn.query_row(
            "SELECT count(*) FROM response_epochs WHERE origin = ?1",
            [origin.as_str()],
            |r| r.get(0),
        )?;
        removed += usize::try_from(n).unwrap_or(0);
    }
    counts.removed = removed.saturating_sub(kept_by_file);
    Ok(counts)
}

fn mode_problem(mode: ImportMode) -> Option<Problem> {
    (mode != ImportMode::Skip && !MODES.contains(&mode)).then(|| {
        Problem::new(
            ProblemCode::InvalidSection,
            format!("import mode {mode:?} is not allowed"),
        )
        .with_section(RESPONSES_SECTION)
    })
}

impl SectionCodec<SectionSummary> for ResponsesCodec {
    fn name(&self) -> &'static str {
        RESPONSES_SECTION
    }

    fn schema(&self) -> u32 {
        RESPONSES_SCHEMA
    }

    /// Tens of MB; the UI shows the size and asks.
    fn default_export(&self) -> bool {
        false
    }

    fn modes(&self) -> &'static [ImportMode] {
        MODES
    }

    fn migrate(&self, from: u32, data: Value) -> Result<Value, SectionError> {
        match from.cmp(&RESPONSES_SCHEMA) {
            std::cmp::Ordering::Equal => Ok(data),
            std::cmp::Ordering::Greater => Err(SectionError::NewerSchema {
                found: from,
                known: RESPONSES_SCHEMA,
            }),
            std::cmp::Ordering::Less => Err(SectionError::NoMigration {
                from,
                to: RESPONSES_SCHEMA,
            }),
        }
    }

    fn validate(&self, data: &Value) -> Result<(), Vec<Problem>> {
        check(data).map(|_| ())
    }

    fn export(&self, conn: &Connection, opts: &ExportOptions) -> Result<Value, StoreError> {
        let mut stmt = conn.prepare(
            "SELECT net, sta, loc, cha, start_s, end_s, origin, format, source_file, \
                    sensitivity, input_units, stage_count, epoch_json \
             FROM response_epochs \
             WHERE origin = 'user' OR ?1 \
             ORDER BY net, sta, loc, cha, start_ms",
        )?;
        let rows = stmt.query_map([opts.include_downloaded], |r| {
            Ok((
                (
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ),
                r.get::<_, f64>(4)?,
                r.get::<_, Option<f64>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, Option<f64>>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, i64>(11)?,
                r.get::<_, String>(12)?,
            ))
        })?;
        let mut epochs = Vec::new();
        for row in rows {
            let (
                (net, sta, loc, cha),
                start_s,
                end_s,
                origin,
                format,
                source_file,
                sensitivity,
                input_units,
                stage_count,
                json,
            ) = row?;
            let origin = ResponseOrigin::parse(&origin).unwrap_or(ResponseOrigin::User);
            epochs.push(EpochDoc {
                nslc: nslc_text(&qn_core::Nslc::new(&net, &sta, &loc, &cha)),
                start: rfc3339(start_s),
                end: end_s.map(rfc3339),
                origin,
                format,
                source_file,
                sensitivity,
                input_units,
                stage_count,
                epoch: serde_json::from_str(&json)?,
            });
        }
        Ok(serde_json::to_value(SectionDoc {
            include_downloaded: opts.include_downloaded,
            epochs,
        })?)
    }

    fn preview(
        &self,
        conn: &Connection,
        incoming: &Value,
        mode: ImportMode,
    ) -> Result<SectionPreview, StoreError> {
        let mut problems = Vec::new();
        let checked = match check(incoming) {
            Ok((_, epochs)) => Some(epochs),
            Err(found) => {
                problems = found;
                None
            }
        };
        problems.extend(mode_problem(mode));
        let blocked = problems.iter().any(|p| !p.code.is_warning());
        let diff = match checked {
            Some(epochs) if !blocked && mode != ImportMode::Skip => {
                SectionDiff::Keyed(counts(conn, &epochs, mode)?)
            }
            _ => SectionDiff::Keyed(ImportCounts::default()),
        };
        Ok(SectionPreview {
            mode,
            diff,
            problems,
        })
    }

    fn import(
        &self,
        tx: &mut WriteTx<'_>,
        incoming: Value,
        mode: ImportMode,
    ) -> Result<ImportCounts, StoreError> {
        if let Some(problem) = mode_problem(mode) {
            return Err(StoreError::Section {
                section: RESPONSES_SECTION.to_owned(),
                source: SectionError::Invalid(problem.message),
            });
        }
        if mode == ImportMode::Skip {
            return Ok(ImportCounts::default());
        }
        let (_, epochs) = check(&incoming).map_err(|problems| StoreError::Section {
            section: RESPONSES_SECTION.to_owned(),
            source: SectionError::Invalid(
                problems
                    .into_iter()
                    .map(|p| p.message)
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
        })?;
        let counts = counts(tx, &epochs, mode)?;
        let deleted = deleted_origins(&epochs, mode);
        for origin in &deleted {
            tx.execute(
                "DELETE FROM response_epochs WHERE origin = ?1",
                [origin.as_str()],
            )?;
        }
        let now = now_unix_s();
        for e in &epochs {
            let local = local_row(tx, &key_of(&e.row))?.and_then(|l| l.origin);
            if !keeps_local(e.origin, local, &deleted) {
                write_row(tx, &e.row, e.origin, true, now)?;
            }
        }
        tx.touch_table(RESPONSES_TABLE);
        Ok(counts)
    }

    fn summary(&self, data: &Value) -> SectionSummary {
        let Ok(doc) = serde_json::from_value::<SectionDoc>(data.clone()) else {
            return SectionSummary::Empty;
        };
        let fdsn = doc
            .epochs
            .iter()
            .filter(|e| e.origin == ResponseOrigin::Fdsn)
            .count();
        let stations: BTreeSet<String> = doc
            .epochs
            .iter()
            .filter_map(|e| nslc_from_text(&e.nslc))
            .map(|n| format!("{}.{}", n.net, n.sta))
            .collect();
        SectionSummary::Responses {
            epochs: doc.epochs.len(),
            imported: doc.epochs.len() - fdsn,
            downloaded: fdsn,
            stations: stations.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use qn_store::{ArchiveOptions, Store, apply, export, preview, read_archive};
    use serde_json::json;

    use super::*;
    use crate::responses::ResponseStore;
    use crate::responses::parse_stationxml_responses;

    /// One synthetic epoch of `sta` (`HHZ`, from 2018) with `gain`.
    fn epoch(sta: &str, label: &str, gain: f64) -> RespEpoch {
        let xml = format!(
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="TW"><Station code="{sta}">
    <Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>{gain}</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
        );
        parse_stationxml_responses(&xml, label).unwrap().remove(0)
    }

    fn local(store: &ResponseStore, sta: &str, origin: ResponseOrigin, gain: f64) {
        let label = match origin {
            ResponseOrigin::User => format!("{sta}.xml"),
            ResponseOrigin::Fdsn => "FDSN (test)".to_owned(),
        };
        // `insert_epochs` never lets a download replace; tests set rows.
        store
            .store()
            .write(|tx| {
                let row = EpochRow::from_epoch(epoch(sta, &label, gain)).unwrap();
                write_row(tx, &row, origin, true, 1)?;
                Ok::<_, StoreError>(())
            })
            .unwrap();
    }

    /// (sta, origin, sensitivity) of every stored epoch.
    fn rows(store: &ResponseStore) -> Vec<(String, String, f64)> {
        store
            .store()
            .read(|c| {
                let mut stmt =
                    c.prepare("SELECT sta, origin, sensitivity FROM response_epochs ORDER BY sta")?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                Ok::<_, StoreError>(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap()
    }

    fn doc(epochs: &[(&str, ResponseOrigin, f64)]) -> Value {
        let epochs: Vec<Value> = epochs
            .iter()
            .map(|(sta, origin, gain)| {
                let ep = epoch(sta, "file.xml", *gain);
                json!({
                    "nslc": format!("TW.{sta}..HHZ"),
                    "start": "2018-01-01T00:00:00Z",
                    "end": null,
                    "origin": origin,
                    "format": ep.format,
                    "source_file": "file.xml",
                    "epoch": serde_json::to_value(&ep).unwrap(),
                })
            })
            .collect();
        json!({ "include_downloaded": true, "epochs": epochs })
    }

    fn counts_of(store: &ResponseStore, data: &Value, mode: ImportMode) -> ImportCounts {
        let p = store
            .store()
            .read(|c| RESPONSES_CODEC.preview(c, data, mode))
            .unwrap();
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        match p.diff {
            SectionDiff::Keyed(c) => c,
            other => panic!("keyed diff expected, got {other:?}"),
        }
    }

    fn import(store: &ResponseStore, data: Value, mode: ImportMode) -> ImportCounts {
        store
            .store()
            .write(|tx| RESPONSES_CODEC.import(tx, data, mode))
            .unwrap()
    }

    fn row(sta: &str, origin: &str, sens: f64) -> (String, String, f64) {
        (sta.to_owned(), origin.to_owned(), sens)
    }

    #[test]
    fn merge_replaces_per_key_keeps_the_rest_and_never_lets_a_download_replace_an_import() {
        use ResponseOrigin::{Fdsn, User};
        let store = ResponseStore::open_in_memory().unwrap();
        local(&store, "ALS", User, 100.0);
        local(&store, "NACB", Fdsn, 200.0);
        local(&store, "TATO", User, 300.0);
        local(&store, "YULB", User, 400.0);
        let data = doc(&[
            ("ALS", User, 111.0),  // user over user: replaced
            ("NACB", User, 222.0), // user over fdsn: replaced, now user
            ("TATO", Fdsn, 333.0), // fdsn over user: the import stays
            ("WIFB", Fdsn, 555.0), // new
        ]);
        let preview = counts_of(&store, &data, ImportMode::Merge);
        let changes = store.store().subscribe();
        let applied = import(&store, data, ImportMode::Merge);
        assert_eq!(applied, preview, "preview and import agree");
        assert_eq!(
            applied,
            ImportCounts {
                added: 1,
                changed: 2,
                removed: 0,
                unchanged: 1,
            }
        );
        assert_eq!(
            rows(&store),
            vec![
                row("ALS", "user", 111.0),
                row("NACB", "user", 222.0),
                row("TATO", "user", 300.0),
                row("WIFB", "fdsn", 555.0),
                row("YULB", "user", 400.0),
            ]
        );
        let change = changes.try_recv().unwrap();
        assert!(change.tables.iter().any(|t| t == RESPONSES_TABLE));
    }

    #[test]
    fn overwrite_deletes_only_the_origins_the_file_has() {
        use ResponseOrigin::{Fdsn, User};
        let store = ResponseStore::open_in_memory().unwrap();
        local(&store, "ALS", User, 100.0);
        local(&store, "NACB", Fdsn, 200.0);
        local(&store, "TATO", User, 300.0);
        // A file of user epochs: local user epochs go, downloads stay.
        let data = doc(&[("ALS", User, 111.0), ("WIFB", User, 555.0)]);
        let preview = counts_of(&store, &data, ImportMode::Overwrite);
        let applied = import(&store, data, ImportMode::Overwrite);
        assert_eq!(applied, preview);
        assert_eq!(
            applied,
            ImportCounts {
                added: 1,
                changed: 1,
                removed: 1,
                unchanged: 0,
            }
        );
        assert_eq!(
            rows(&store),
            vec![
                row("ALS", "user", 111.0),
                row("NACB", "fdsn", 200.0),
                row("WIFB", "user", 555.0),
            ]
        );

        // A file of downloads only: local downloads go, imports stay, and a
        // download does not replace an import.
        let data = doc(&[("ALS", Fdsn, 999.0), ("YULB", Fdsn, 444.0)]);
        let preview = counts_of(&store, &data, ImportMode::Overwrite);
        let applied = import(&store, data, ImportMode::Overwrite);
        assert_eq!(applied, preview);
        assert_eq!(
            applied,
            ImportCounts {
                added: 1,
                changed: 0,
                removed: 1,
                unchanged: 1,
            }
        );
        assert_eq!(
            rows(&store),
            vec![
                row("ALS", "user", 111.0),
                row("WIFB", "user", 555.0),
                row("YULB", "fdsn", 444.0),
            ]
        );

        // A file with both origins replaces everything.
        let data = doc(&[("ALS", Fdsn, 999.0), ("TATO", User, 333.0)]);
        let applied = import(&store, data, ImportMode::Overwrite);
        assert_eq!(applied.removed, 2);
        assert_eq!(
            rows(&store),
            vec![row("ALS", "fdsn", 999.0), row("TATO", "user", 333.0)]
        );
    }

    #[test]
    fn export_writes_imports_unless_downloads_are_asked_for_and_round_trips() {
        use ResponseOrigin::{Fdsn, User};
        let store = ResponseStore::open_in_memory().unwrap();
        local(&store, "ALS", User, 100.0);
        local(&store, "NACB", Fdsn, 200.0);
        let mine = store
            .store()
            .read(|c| RESPONSES_CODEC.export(c, &ExportOptions::default()))
            .unwrap();
        assert_eq!(mine["include_downloaded"], json!(false));
        assert_eq!(mine["epochs"].as_array().unwrap().len(), 1);
        // As in `subscriptions`: an empty location is written `--`.
        assert_eq!(mine["epochs"][0]["nslc"], json!("TW.ALS.--.HHZ"));
        assert_eq!(mine["epochs"][0]["start"], json!("2018-01-01T00:00:00Z"));
        assert_eq!(mine["epochs"][0]["end"], Value::Null);
        assert_eq!(mine["epochs"][0]["origin"], json!("user"));
        assert_eq!(mine["epochs"][0]["sensitivity"], json!(100.0));
        assert!(RESPONSES_CODEC.validate(&mine).is_ok());
        assert!(!RESPONSES_CODEC.default_export());

        // The whole archive: export with downloads, overwrite a fresh store.
        let mut opts = ArchiveOptions::new("test", 1_800_000_000);
        opts.section.include_downloaded = true;
        let codecs: [&dyn SectionCodec<SectionSummary>; 1] = [&RESPONSES_CODEC];
        let file = export(store.store(), &codecs, Some(&[RESPONSES_SECTION]), &opts).unwrap();
        let archive = read_archive(&file.bytes).unwrap();
        let other = ResponseStore::new(Store::in_memory().unwrap());
        local(&other, "TATO", User, 300.0);
        let p = preview(other.store(), &codecs, &archive).unwrap();
        let mut plan = p.default_plan();
        plan.insert(RESPONSES_SECTION.to_owned(), ImportMode::Overwrite);
        apply(other.store(), &codecs, &archive, &plan).unwrap();
        assert_eq!(rows(&other), rows(&store));
        let again = other
            .store()
            .read(|c| {
                let mut o = ExportOptions::default();
                o.include_downloaded = true;
                RESPONSES_CODEC.export(c, &o)
            })
            .unwrap();
        assert_eq!(again, archive.section(RESPONSES_SECTION).unwrap().data);
    }

    #[test]
    fn a_bad_epoch_is_refused_and_skip_changes_nothing() {
        use ResponseOrigin::User;
        let store = ResponseStore::open_in_memory().unwrap();
        local(&store, "ALS", User, 100.0);
        let good = doc(&[("NACB", User, 1.0)]);
        let mut wrong_nslc = good.clone();
        wrong_nslc["epochs"][0]["nslc"] = json!("TW.ALS..HHZ");
        let mut wrong_start = good.clone();
        wrong_start["epochs"][0]["start"] = json!("2019-01-01T00:00:00Z");
        let mut not_time = good.clone();
        not_time["epochs"][0]["start"] = json!("yesterday");
        let mut not_epoch = good.clone();
        not_epoch["epochs"][0]["epoch"] = json!({ "net": 1 });
        let duplicate = doc(&[("NACB", User, 1.0), ("NACB", User, 2.0)]);
        for bad in [wrong_nslc, wrong_start, not_time, not_epoch, duplicate] {
            assert!(RESPONSES_CODEC.validate(&bad).is_err(), "{bad}");
            let p = store
                .store()
                .read(|c| RESPONSES_CODEC.preview(c, &bad, ImportMode::Merge))
                .unwrap();
            assert!(!p.problems.is_empty());
            assert!(
                store
                    .store()
                    .write(|tx| RESPONSES_CODEC.import(tx, bad.clone(), ImportMode::Merge))
                    .is_err()
            );
        }
        assert_eq!(
            import(&store, good, ImportMode::Skip),
            ImportCounts::default()
        );
        assert_eq!(rows(&store), vec![row("ALS", "user", 100.0)]);
        assert_eq!(
            RESPONSES_CODEC.summary(&doc(&[("NACB", User, 1.0)])),
            SectionSummary::Responses {
                epochs: 1,
                imported: 1,
                downloaded: 0,
                stations: 1,
            }
        );
        assert_eq!(
            RESPONSES_CODEC.summary(&json!({"epochs": "junk"})),
            SectionSummary::Empty
        );
    }
}
