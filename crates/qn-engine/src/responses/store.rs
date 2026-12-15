//! The response epochs as a typed view over the settings store
//! (docs/STATE.md 3.3, P15).
//!
//! - Writes go through [`Store::write`] and mark the `response_epochs`
//!   table, so the store's change notice reaches every window (the
//!   `responses` notice) and every engine (`RefreshResponses`), whichever
//!   window or engine wrote (D18).
//! - Lookups go through the store's reader pool, so engines never wait for
//!   a writer.
//! - Each row carries its `origin`: `user` for an imported file, `fdsn` for
//!   an epoch downloaded with `level=response`. A download never replaces
//!   an epoch already stored; an import replaces whatever it collides with.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use qn_core::Nslc;
use qn_dsp::RespEpoch;
use qn_store::{Store, StoreError, WriteTx};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{
    ChannelKey, ResponseEpochEntry, ResponseEpochSpan, ResponseImportStats,
    ResponseInventorySummary, ResponseLookup, collect_files_with_labels, epoch_to_ms,
    horizontal_alias, now_unix_s, parse_response_file, parse_stationxml_responses,
};

/// The store table the epochs live in.
pub const RESPONSES_TABLE: &str = "response_epochs";

/// Where an epoch came from (docs/SETTINGS_FORMAT.md 4.14).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseOrigin {
    /// Imported from a file: the user's own data, never regenerable.
    User,
    /// Downloaded from an FDSN station service with `level=response`.
    Fdsn,
}

impl ResponseOrigin {
    /// The `origin` column value.
    pub fn as_str(self) -> &'static str {
        match self {
            ResponseOrigin::User => "user",
            ResponseOrigin::Fdsn => "fdsn",
        }
    }

    /// The column value read back; anything else is `None`.
    pub fn parse(raw: &str) -> Option<ResponseOrigin> {
        match raw {
            "user" => Some(ResponseOrigin::User),
            "fdsn" => Some(ResponseOrigin::Fdsn),
            _ => None,
        }
    }

    /// The rule of the one-time migration (docs/STATE.md 3.4): the FDSN
    /// cache labelled its epochs `FDSN (<endpoint>)`; everything else was
    /// imported.
    pub fn of_source_file(source_file: &str) -> ResponseOrigin {
        let head = source_file.get(..6).unwrap_or("");
        if head.eq_ignore_ascii_case("FDSN (") {
            ResponseOrigin::Fdsn
        } else {
            ResponseOrigin::User
        }
    }
}

/// The columns of one `response_epochs` row, derived from its epoch.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EpochRow {
    pub(crate) net: String,
    pub(crate) sta: String,
    pub(crate) loc: String,
    pub(crate) cha: String,
    pub(crate) start_ms: i64,
    pub(crate) end_ms: Option<i64>,
    pub(crate) start_s: f64,
    pub(crate) end_s: Option<f64>,
    pub(crate) format: String,
    pub(crate) source_file: String,
    pub(crate) stage_count: i64,
    pub(crate) sensitivity: Option<f64>,
    pub(crate) input_units: String,
    pub(crate) epoch_json: String,
}

impl EpochRow {
    /// The row of `ep`, with its codes normalised (upper case, `--` and
    /// `??` locations empty) in the row and in the stored epoch.
    pub(crate) fn from_epoch(mut ep: RespEpoch) -> Result<EpochRow, serde_json::Error> {
        let key = ChannelKey::from_parts(&ep.net, &ep.sta, &ep.loc, &ep.cha);
        ep.net = key.net;
        ep.sta = key.sta;
        ep.loc = key.loc;
        ep.cha = key.cha;
        let sens = ep.overall_sensitivity();
        let input_units = ep
            .stages
            .first()
            .map(|s| s.input_units.clone())
            .unwrap_or_default();
        let epoch_json = serde_json::to_string(&ep)?;
        Ok(EpochRow {
            start_ms: epoch_to_ms(ep.start),
            end_ms: ep.end.map(epoch_to_ms),
            start_s: ep.start,
            end_s: ep.end,
            stage_count: i64::try_from(ep.stages.len()).unwrap_or(i64::MAX),
            sensitivity: (sens.is_finite() && sens != 0.0).then_some(sens),
            input_units,
            epoch_json,
            format: ep.format,
            source_file: ep.source_file,
            net: ep.net,
            sta: ep.sta,
            loc: ep.loc,
            cha: ep.cha,
        })
    }
}

/// Insert or replace one row; the new row's origin wins.
const UPSERT_SQL: &str = "INSERT INTO response_epochs (\
        net, sta, loc, cha, start_ms, end_ms, start_s, end_s, \
        format, source_file, stage_count, sensitivity, input_units, \
        epoch_json, updated_at, origin\
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16) \
     ON CONFLICT(net, sta, loc, cha, start_ms) DO UPDATE SET \
        end_ms = excluded.end_ms, \
        start_s = excluded.start_s, \
        end_s = excluded.end_s, \
        format = excluded.format, \
        source_file = excluded.source_file, \
        stage_count = excluded.stage_count, \
        sensitivity = excluded.sensitivity, \
        input_units = excluded.input_units, \
        epoch_json = excluded.epoch_json, \
        updated_at = excluded.updated_at, \
        origin = excluded.origin";

/// Insert one row unless its key is stored already.
const INSERT_NEW_SQL: &str = "INSERT OR IGNORE INTO response_epochs (\
        net, sta, loc, cha, start_ms, end_ms, start_s, end_s, \
        format, source_file, stage_count, sensitivity, input_units, \
        epoch_json, updated_at, origin\
     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)";

/// Write `row` with `origin`. `replace` upserts; otherwise an existing row
/// with the same key is kept. Returns the rows changed (0 or 1).
pub(crate) fn write_row(
    conn: &Connection,
    row: &EpochRow,
    origin: ResponseOrigin,
    replace: bool,
    updated_at: i64,
) -> Result<usize, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(if replace { UPSERT_SQL } else { INSERT_NEW_SQL })?;
    stmt.execute(params![
        row.net,
        row.sta,
        row.loc,
        row.cha,
        row.start_ms,
        row.end_ms,
        row.start_s,
        row.end_s,
        row.format,
        row.source_file,
        row.stage_count,
        row.sensitivity,
        row.input_units,
        row.epoch_json,
        updated_at,
        origin.as_str(),
    ])
}

/// Whether a row with `row`'s key is stored.
fn row_exists(conn: &Connection, row: &EpochRow) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT 1 FROM response_epochs \
         WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5",
    )?;
    Ok(stmt
        .query_row(
            params![row.net, row.sta, row.loc, row.cha, row.start_ms],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// The response epochs in the settings store. Cheap to clone: every clone
/// shares the store and the last import's counts.
#[derive(Clone)]
pub struct ResponseStore {
    store: Store,
    last_import: Arc<Mutex<Option<ResponseImportStats>>>,
}

impl std::fmt::Debug for ResponseStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResponseStore")
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl ResponseStore {
    /// The view over `store`'s `response_epochs` table.
    pub fn new(store: Store) -> ResponseStore {
        ResponseStore {
            store,
            last_import: Arc::new(Mutex::new(None)),
        }
    }

    /// A view over a private in-memory store (tests, headless checks).
    pub fn open_in_memory() -> Result<ResponseStore, String> {
        Store::in_memory()
            .map(ResponseStore::new)
            .map_err(|e| format!("open memory store: {e}"))
    }

    /// The store underneath.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// `meta.revision` of the store: it grows with every write.
    pub fn revision(&self) -> Result<u64, StoreError> {
        self.store.revision()
    }

    fn last_import(&self) -> MutexGuard<'_, Option<ResponseImportStats>> {
        self.last_import
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// One write that changes the table. `last_import` is set inside the
    /// transaction, so the change notice the commit sends already carries
    /// it; a write that fails puts the previous value back.
    fn write_table<T>(
        &self,
        stats: Option<Option<ResponseImportStats>>,
        f: impl FnOnce(&mut WriteTx<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let before = self.last_import().clone();
        let result = self.store.write(|tx| {
            let out = f(tx)?;
            tx.touch_table(RESPONSES_TABLE);
            if let Some(stats) = stats {
                *self.last_import() = stats;
            }
            Ok(out)
        });
        if result.is_err() {
            *self.last_import() = before;
        }
        result
    }

    /// Parses all given files and directories (recursively) and upserts their
    /// epochs as `user` rows. A stored epoch with the same
    /// `(net, sta, loc, cha, start_ms)` is replaced, a downloaded one too.
    pub fn import_paths(&self, paths: &[PathBuf]) -> Result<ResponseInventorySummary, String> {
        let mut files: Vec<(PathBuf, String)> = Vec::new();
        for src in paths {
            if src.is_dir() {
                let root_name = src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                collect_files_with_labels(src, src, &root_name, &mut files);
            } else if src.is_file() {
                let label = src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| src.display().to_string());
                files.push((src.clone(), label));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));

        // Parse files in parallel across cores before writing in one transaction.
        let parsed: Vec<(String, Result<Vec<RespEpoch>, String>)> = files
            .par_iter()
            .map(|(path, label)| (label.clone(), parse_response_file(path, label)))
            .collect();

        let mut stats = ResponseImportStats {
            files_scanned: files.len(),
            ..Default::default()
        };
        let mut rows = Vec::new();
        for (label, res) in parsed {
            match res {
                Ok(epochs) => {
                    for ep in epochs {
                        match EpochRow::from_epoch(ep) {
                            Ok(row) => rows.push(row),
                            Err(_) => stats
                                .errors
                                .push(format!("{label}: serialize epoch failed")),
                        }
                    }
                }
                Err(err) => {
                    if stats.errors.len() < 20 {
                        stats.errors.push(format!("{label}: {err}"));
                    }
                }
            }
        }
        let now = now_unix_s();
        let before = self.last_import().clone();
        let written = self.store.write(|tx| {
            for row in &rows {
                if row_exists(tx, row)? {
                    stats.replaced += 1;
                } else {
                    stats.added += 1;
                }
                write_row(tx, row, ResponseOrigin::User, true, now)?;
            }
            // Even an import that added nothing changes the summary (its
            // counts and errors), so every window hears about it.
            tx.touch_table(RESPONSES_TABLE);
            *self.last_import() = Some(stats);
            Ok::<_, StoreError>(())
        });
        if let Err(e) = written {
            *self.last_import() = before;
            return Err(format!("import responses: {e}"));
        }
        Ok(self.summary())
    }

    /// Stores parsed epochs as `origin` rows in one write. A `user` epoch
    /// replaces a stored one with the same key; an `fdsn` epoch (the
    /// automatic StationXML cache) never does. Returns the rows written.
    pub fn insert_epochs(
        &self,
        epochs: Vec<RespEpoch>,
        origin: ResponseOrigin,
    ) -> Result<usize, String> {
        let rows: Vec<EpochRow> = epochs
            .into_iter()
            .filter_map(|ep| EpochRow::from_epoch(ep).ok())
            .collect();
        if rows.is_empty() {
            return Ok(0);
        }
        let now = now_unix_s();
        let replace = origin == ResponseOrigin::User;
        // A write that adds nothing still commits (and bumps the revision),
        // but it does not mark the table, so nobody refreshes for it.
        self.store
            .write(|tx| {
                let mut written = 0usize;
                for row in &rows {
                    written += write_row(tx, row, origin, replace, now)?;
                }
                if written > 0 {
                    tx.touch_table(RESPONSES_TABLE);
                }
                Ok::<_, StoreError>(written)
            })
            .map_err(|e| format!("store response epochs: {e}"))
    }

    /// Looks up the active response epoch for `(nslc, epoch_s)`, with the
    /// location and horizontal-component fallbacks.
    pub fn lookup(&self, nslc: &Nslc, epoch_s: f64) -> ResponseLookup {
        let key = ChannelKey::from_nslc(nslc);
        self.store
            .read(|conn| Ok::<_, StoreError>(lookup_in(conn, &key, epoch_s)))
            .unwrap_or(ResponseLookup::NotFound)
    }

    /// Searches stored response epochs by free-text tokens (network, station,
    /// channel, format, or source file name).
    pub fn query(&self, filter: &str, limit: usize) -> Result<Vec<ResponseEpochEntry>, String> {
        let tokens: Vec<String> = filter
            .split_whitespace()
            .map(|t| t.trim().to_ascii_uppercase())
            .filter(|t| !t.is_empty())
            .collect();
        let cap = i64::try_from(limit.clamp(1, 500)).unwrap_or(500);

        let mut sql = String::from(
            "SELECT net, sta, loc, cha, start_ms, start_s, end_s, format, source_file, \
                    stage_count, sensitivity, input_units \
             FROM response_epochs ",
        );
        let mut bind_values: Vec<rusqlite::types::Value> = Vec::new();
        if !tokens.is_empty() {
            sql.push_str("WHERE ");
            for (idx, tok) in tokens.iter().enumerate() {
                if idx > 0 {
                    sql.push_str(" AND ");
                }
                sql.push_str(
                    "UPPER(net || '.' || sta || '.' || loc || '.' || cha || ' ' || source_file || ' ' || format) LIKE ?",
                );
                bind_values.push(rusqlite::types::Value::Text(format!("%{tok}%")));
            }
        }
        sql.push_str(" ORDER BY net ASC, sta ASC, loc ASC, cha ASC, start_ms DESC LIMIT ?");
        bind_values.push(rusqlite::types::Value::Integer(cap));

        self.store
            .read(|conn| {
                let mut stmt = conn.prepare(&sql)?;
                let rows =
                    stmt.query_map(rusqlite::params_from_iter(bind_values.iter()), |row| {
                        Ok(ResponseEpochEntry {
                            net: row.get(0)?,
                            sta: row.get(1)?,
                            loc: row.get(2)?,
                            cha: row.get(3)?,
                            start_ms: row.get(4)?,
                            start: row.get(5)?,
                            end: row.get(6)?,
                            format: row.get(7)?,
                            source_file: row.get(8)?,
                            stage_count: usize::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
                            sensitivity: row.get(10)?,
                            input_units: row.get(11)?,
                        })
                    })?;
                Ok::<_, StoreError>(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .map_err(|e| format!("query responses: {e}"))
    }

    /// Deletes one response epoch identified by its primary key.
    pub fn delete_epoch(
        &self,
        net: &str,
        sta: &str,
        loc: &str,
        cha: &str,
        start_ms: i64,
    ) -> Result<ResponseInventorySummary, String> {
        let key = ChannelKey::from_parts(net, sta, loc, cha);
        self.write_table(None, |tx| {
            Ok(tx.execute(
                "DELETE FROM response_epochs \
                 WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5",
                params![key.net, key.sta, key.loc, key.cha, start_ms],
            )?)
        })
        .map_err(|e| format!("delete response epoch: {e}"))?;
        Ok(self.summary())
    }

    /// Removes every response epoch, imported and downloaded.
    pub fn clear(&self) -> Result<ResponseInventorySummary, String> {
        self.write_table(Some(None), |tx| {
            Ok(tx.execute("DELETE FROM response_epochs", [])?)
        })
        .map_err(|e| format!("clear response epochs: {e}"))?;
        Ok(self.summary())
    }

    /// Aggregate counts for Settings and the analysis window.
    pub fn summary(&self) -> ResponseInventorySummary {
        self.summary_with_revision().0
    }

    /// [`Self::summary`] and the store revision it was read at, from one
    /// snapshot: what the `responses` notice carries.
    pub fn summary_with_revision(&self) -> (ResponseInventorySummary, u64) {
        let mut out = ResponseInventorySummary {
            db_path: self
                .store
                .path()
                .map_or_else(|| ":memory:".to_owned(), |p| p.display().to_string()),
            last_import: self.last_import().clone(),
            ..Default::default()
        };
        let revision = self
            .store
            .read(|conn| {
                let snapshot = conn.unchecked_transaction()?;
                let (epochs, channels, stations) = snapshot.query_row(
                    "SELECT COUNT(*), \
                            COUNT(DISTINCT net || '.' || sta || '.' || loc || '.' || cha), \
                            COUNT(DISTINCT net || '.' || sta) \
                     FROM response_epochs",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )?;
                out.epoch_count = usize::try_from(epochs).unwrap_or(0);
                out.channel_count = usize::try_from(channels).unwrap_or(0);
                out.station_count = usize::try_from(stations).unwrap_or(0);
                let mut stmt = snapshot
                    .prepare("SELECT DISTINCT format FROM response_epochs ORDER BY format ASC")?;
                out.formats = stmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);
                qn_store::read_revision(&snapshot)
            })
            .unwrap_or(0);
        (out, revision)
    }
}

/// The lookup with its fallbacks, on one connection.
fn lookup_in(conn: &Connection, key: &ChannelKey, epoch_s: f64) -> ResponseLookup {
    let try_with_loc_fallback = |k: &ChannelKey| -> Option<ResponseLookup> {
        if let Some(found) = lookup_for_key(conn, k, epoch_s) {
            return Some(found);
        }
        // Loc fallback when waveform has "" or "00": prefer "00" if waveform is ""
        // and "00" exists, otherwise use the sole distinct loc in the DB.
        if k.loc.is_empty() || k.loc == "00" {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT DISTINCT loc FROM response_epochs \
                     WHERE net = ?1 AND sta = ?2 AND cha = ?3 AND loc != ?4 LIMIT 4",
                )
                .ok()?;
            let locs: Vec<String> = stmt
                .query_map(params![k.net, k.sta, k.cha, k.loc], |r| r.get(0))
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default();
            let picked_loc = if k.loc.is_empty() && locs.iter().any(|l| l == "00") {
                Some("00".to_string())
            } else if locs.len() == 1 {
                Some(locs[0].clone())
            } else {
                None
            };
            if let Some(loc) = picked_loc {
                let fallback = ChannelKey { loc, ..k.clone() };
                if let Some(found) = lookup_for_key(conn, &fallback, epoch_s) {
                    return Some(found);
                }
            }
        }
        None
    };

    if let Some(found) = try_with_loc_fallback(key) {
        return found;
    }

    // Horizontal component alias fallback (N <-> 1, E <-> 2) for sensors whose
    // RESP files label orthogonal horizontals as 1/2 while waveforms use N/E
    // (or vice versa, e.g. CWASN HH1/HH2 vs HHN/HHE).
    if let Some(alt_cha) = horizontal_alias(&key.cha) {
        let alt = ChannelKey {
            cha: alt_cha,
            ..key.clone()
        };
        if let Some(found) = try_with_loc_fallback(&alt) {
            return found;
        }
    }

    ResponseLookup::NotFound
}

fn lookup_for_key(conn: &Connection, key: &ChannelKey, epoch_s: f64) -> Option<ResponseLookup> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT start_s, end_s, source_file, format, epoch_json \
             FROM response_epochs \
             WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 \
             ORDER BY start_ms DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map(params![key.net, key.sta, key.loc, key.cha], |row| {
            Ok((
                row.get::<_, f64>(0)?,
                row.get::<_, Option<f64>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .ok()?;

    let mut spans = Vec::new();
    for item in rows.flatten() {
        let (start, end, source_file, format, json) = item;
        if epoch_s >= start
            && end.is_none_or(|e| epoch_s <= e)
            && let Ok(ep) = serde_json::from_str::<RespEpoch>(&json)
        {
            return Some(ResponseLookup::Matched(ep));
        }
        spans.push(ResponseEpochSpan {
            start,
            end,
            source_file,
            format,
        });
    }
    if spans.is_empty() {
        None
    } else {
        Some(ResponseLookup::OutOfRange(spans))
    }
}

// ------------------------------------------------------------ the static

static INSTALLED: OnceLock<RwLock<Option<ResponseStore>>> = OnceLock::new();

/// Held by unit tests that install a store, so they do not swap it under
/// each other.
#[cfg(test)]
pub(crate) static INSTALL_TEST_LOCK: Mutex<()> = Mutex::new(());

fn slot() -> &'static RwLock<Option<ResponseStore>> {
    INSTALLED.get_or_init(|| RwLock::new(None))
}

/// Makes `responses` the store the free functions below use. The desktop
/// shell installs [`crate::SharedState::responses`] once at setup, so every
/// engine of the process looks up and caches into the one table
/// (docs/STATE.md 3.2). Installing again replaces it.
pub fn install_responses(responses: ResponseStore) {
    *slot().write().unwrap_or_else(PoisonError::into_inner) = Some(responses);
}

/// The store [`install_responses`] installed, if any.
pub fn installed_responses() -> Option<ResponseStore> {
    slot()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn installed_or_err() -> Result<ResponseStore, String> {
    installed_responses().ok_or_else(|| "response store is not initialized".to_string())
}

/// Imports files and/or directories into the installed store as `user`
/// epochs, replacing stored epochs with the same key.
pub fn import_response_paths(paths: &[PathBuf]) -> Result<ResponseInventorySummary, String> {
    installed_or_err()?.import_paths(paths)
}

/// Looks up the active response epoch for `(nslc, epoch_s)`.
pub fn lookup_response(nslc: &Nslc, epoch_s: f64) -> ResponseLookup {
    installed_responses()
        .map(|s| s.lookup(nslc, epoch_s))
        .unwrap_or(ResponseLookup::NotFound)
}

/// True when the store holds an epoch of `nslc` in force at `epoch_s`.
pub fn has_response_at(nslc: &Nslc, epoch_s: f64) -> bool {
    matches!(lookup_response(nslc, epoch_s), ResponseLookup::Matched(_))
}

/// Parses an FDSN StationXML (`level=response`) payload and caches its epochs
/// as `fdsn` rows, never replacing an epoch already stored. Returns how many
/// were added; 0 without an installed store.
pub fn import_stationxml_str(xml: &str, source_label: &str) -> Result<usize, String> {
    let epochs = parse_stationxml_responses(xml, source_label)?;
    if epochs.is_empty() {
        return Ok(0);
    }
    let Some(store) = installed_responses() else {
        return Ok(0);
    };
    store.insert_epochs(epochs, ResponseOrigin::Fdsn)
}

/// The summary of the installed store; empty without one.
pub fn responses_summary() -> ResponseInventorySummary {
    installed_responses()
        .map(|s| s.summary())
        .unwrap_or_default()
}

/// Searches the installed store.
pub fn query_responses(filter: &str, limit: usize) -> Result<Vec<ResponseEpochEntry>, String> {
    match installed_responses() {
        Some(s) => s.query(filter, limit),
        None => Ok(Vec::new()),
    }
}

/// Deletes one epoch from the installed store.
pub fn delete_response_epoch(
    net: &str,
    sta: &str,
    loc: &str,
    cha: &str,
    start_ms: i64,
) -> Result<ResponseInventorySummary, String> {
    installed_or_err()?.delete_epoch(net, sta, loc, cha, start_ms)
}

/// Removes every epoch from the installed store.
pub fn clear_responses() -> Result<ResponseInventorySummary, String> {
    installed_or_err()?.clear()
}
