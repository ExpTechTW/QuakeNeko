//! The response epochs as a typed view over the settings store
//! (docs/STATE.md, "Responses").
//!
//! - Writes go through [`Store::write`] and mark the `response_epochs`
//!   table, so the store's change notice reaches every window (the
//!   `responses` notice) and every engine (`RefreshResponses`), whichever
//!   window or engine wrote.
//! - Lookups go through the store's reader pool, so engines never wait for
//!   a writer.
//! - Each row carries its `origin`: `user` for an imported file, `fdsn` for
//!   an epoch downloaded with `level=response`. A download never replaces
//!   an epoch already stored; an import replaces whatever it collides with.
//! - The **temporary** epochs are a second view of the same shape over a
//!   private in-memory store ([`ResponseStore::open_temporary`]): what the
//!   user chose to use only until QuakeNeko quits. Nothing about it touches
//!   the settings file. Lookups prefer it at the same channel match
//!   ([`lookup_in_stores`]); saving copies its rows into the saved store
//!   ([`ResponseStore::promote_all_into`]). Its writes mark the same table
//!   name in its own store, so the desktop shell hears of them the same way.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use qn_core::Nslc;
use qn_dsp::RespEpoch;
use qn_store::{Store, StoreError, WriteTx};
use rayon::prelude::*;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::{
    ChannelKey, ResponseEpochEntry, ResponseEpochSpan, ResponseHit, ResponseImportStats,
    ResponseInventorySummary, ResponseLookup, ResponseMatch, collect_files_with_labels,
    epoch_to_ms, horizontal_alias, now_unix_s, parse_response_file, parse_stationxml_responses,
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

/// The rows stored.
fn row_count(conn: &Connection) -> Result<usize, rusqlite::Error> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM response_epochs", [], |r| r.get(0))?;
    Ok(usize::try_from(n).unwrap_or(0))
}

/// Every column of the rows [`EpochRow::from_epoch`] writes, in its order.
const SELECT_ROWS_SQL: &str = "SELECT net, sta, loc, cha, start_ms, end_ms, start_s, end_s, \
        format, source_file, stage_count, sensitivity, input_units, epoch_json \
     FROM response_epochs";

/// The rows of one key (`Some`), or every row.
fn read_rows(
    conn: &Connection,
    key: Option<&(ChannelKey, i64)>,
) -> Result<Vec<EpochRow>, rusqlite::Error> {
    let map = |row: &rusqlite::Row<'_>| {
        Ok(EpochRow {
            net: row.get(0)?,
            sta: row.get(1)?,
            loc: row.get(2)?,
            cha: row.get(3)?,
            start_ms: row.get(4)?,
            end_ms: row.get(5)?,
            start_s: row.get(6)?,
            end_s: row.get(7)?,
            format: row.get(8)?,
            source_file: row.get(9)?,
            stage_count: row.get(10)?,
            sensitivity: row.get(11)?,
            input_units: row.get(12)?,
            epoch_json: row.get(13)?,
        })
    };
    match key {
        Some((key, start_ms)) => {
            let mut stmt = conn.prepare(&format!(
                "{SELECT_ROWS_SQL} \
                 WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5"
            ))?;
            let rows =
                stmt.query_map(params![key.net, key.sta, key.loc, key.cha, start_ms], map)?;
            rows.collect()
        }
        None => {
            let mut stmt = conn.prepare(&format!(
                "{SELECT_ROWS_SQL} ORDER BY net, sta, loc, cha, start_ms"
            ))?;
            let rows = stmt.query_map([], map)?;
            rows.collect()
        }
    }
}

/// The response epochs in the settings store, or the temporary ones
/// ([`Self::open_temporary`]). Cheap to clone: every clone shares the store
/// and the last import's counts.
#[derive(Clone)]
pub struct ResponseStore {
    store: Store,
    last_import: Arc<Mutex<Option<ResponseImportStats>>>,
    temporary: bool,
}

impl std::fmt::Debug for ResponseStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResponseStore")
            .field("store", &self.store)
            .field("temporary", &self.temporary)
            .finish_non_exhaustive()
    }
}

impl ResponseStore {
    /// The view over `store`'s `response_epochs` table.
    pub fn new(store: Store) -> ResponseStore {
        ResponseStore {
            store,
            last_import: Arc::new(Mutex::new(None)),
            temporary: false,
        }
    }

    /// A view over a private in-memory store (tests, headless checks).
    pub fn open_in_memory() -> Result<ResponseStore, String> {
        Store::in_memory()
            .map(ResponseStore::new)
            .map_err(|e| format!("open memory store: {e}"))
    }

    /// The temporary epochs: a view over a new private in-memory store,
    /// gone with the last clone. Its query rows say `temporary`. The
    /// desktop shell makes one per process ([`crate::SharedState`]).
    pub fn open_temporary() -> Result<ResponseStore, StoreError> {
        Ok(ResponseStore {
            temporary: true,
            ..ResponseStore::new(Store::in_memory()?)
        })
    }

    /// True for the temporary epochs ([`Self::open_temporary`]).
    pub fn is_temporary(&self) -> bool {
        self.temporary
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
            let stored_before = row_count(tx)?;
            for row in &rows {
                write_row(tx, row, ResponseOrigin::User, true, now)?;
            }
            // One transaction, no deletes: the rows the table grew by are
            // the keys it did not hold (a key repeated within the import
            // counts once), and every other row written replaced one.
            stats.added = row_count(tx)?.saturating_sub(stored_before);
            stats.replaced = rows.len().saturating_sub(stats.added);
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
        self.lookup_with_match(nslc, epoch_s).0
    }

    /// [`Self::lookup`], with how the channel of what it found matched: the
    /// step of the fallbacks that answered, for a matched epoch and for
    /// spans out of range alike; `None` for [`ResponseLookup::NotFound`].
    pub fn lookup_with_match(
        &self,
        nslc: &Nslc,
        epoch_s: f64,
    ) -> (ResponseLookup, Option<ResponseMatch>) {
        let key = ChannelKey::from_nslc(nslc);
        self.store
            .read(|conn| Ok::<_, StoreError>(lookup_in(conn, &key, epoch_s)))
            .unwrap_or((ResponseLookup::NotFound, None))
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
                            temporary: self.temporary,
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

    /// Copies the epoch `(net, sta, loc, cha, start_ms)` of this store into
    /// `saved` as a `user` row, replacing a saved epoch with the same key as
    /// an import does, then removes it here: saving a temporary epoch. The
    /// parsed row is copied, so the file it came from is not needed. Returns
    /// the epochs moved (0 when the key is not here).
    pub fn promote_epoch_into(
        &self,
        saved: &ResponseStore,
        net: &str,
        sta: &str,
        loc: &str,
        cha: &str,
        start_ms: i64,
    ) -> Result<usize, String> {
        let key = (ChannelKey::from_parts(net, sta, loc, cha), start_ms);
        self.promote_into(saved, Some(&key))
    }

    /// [`Self::promote_epoch_into`] for every epoch of this store: saving
    /// all temporary epochs. This store is left empty unless an epoch was
    /// replaced here meanwhile.
    pub fn promote_all_into(&self, saved: &ResponseStore) -> Result<usize, String> {
        self.promote_into(saved, None)
    }

    fn promote_into(
        &self,
        saved: &ResponseStore,
        key: Option<&(ChannelKey, i64)>,
    ) -> Result<usize, String> {
        if Arc::ptr_eq(&self.last_import, &saved.last_import) {
            return Err("save responses: the source and the target are one store".into());
        }
        let rows = self
            .store
            .read(|conn| read_rows(conn, key).map_err(StoreError::from))
            .map_err(|e| format!("read response epochs: {e}"))?;
        if rows.is_empty() {
            return Ok(0);
        }
        let now = now_unix_s();
        saved
            .write_table(None, |tx| {
                for row in &rows {
                    write_row(tx, row, ResponseOrigin::User, true, now)?;
                }
                Ok(())
            })
            .map_err(|e| format!("save response epochs: {e}"))?;
        // Only the rows copied: one replaced here meanwhile stays.
        self.write_table(None, |tx| {
            let mut stmt = tx.prepare_cached(
                "DELETE FROM response_epochs \
                 WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5 \
                   AND epoch_json = ?6",
            )?;
            for row in &rows {
                stmt.execute(params![
                    row.net,
                    row.sta,
                    row.loc,
                    row.cha,
                    row.start_ms,
                    row.epoch_json
                ])?;
            }
            Ok(())
        })
        .map_err(|e| format!("remove saved temporary epochs: {e}"))?;
        Ok(rows.len())
    }

    /// Aggregate counts for Settings and the analysis window.
    pub fn summary(&self) -> ResponseInventorySummary {
        self.summary_with_revision().0
    }

    /// [`Self::summary`] and the store revision it was read at, from one
    /// snapshot: what the `responses` notice carries. The last import's
    /// counts are read once the snapshot is open: a write sets them before
    /// it commits, so a summary at a write's revision always has them.
    pub fn summary_with_revision(&self) -> (ResponseInventorySummary, u64) {
        let mut out = ResponseInventorySummary {
            db_path: self
                .store
                .path()
                .map_or_else(|| ":memory:".to_owned(), |p| p.display().to_string()),
            ..Default::default()
        };
        let revision = self
            .store
            .read(|conn| {
                let snapshot = conn.unchecked_transaction()?;
                let revision = qn_store::read_revision(&snapshot)?;
                out.last_import = self.last_import().clone();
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
                Ok::<_, StoreError>(revision)
            })
            .unwrap_or(0);
        (out, revision)
    }
}

/// The lookup with its fallbacks, on one connection, and the step of the
/// fallbacks that answered.
fn lookup_in(
    conn: &Connection,
    key: &ChannelKey,
    epoch_s: f64,
) -> (ResponseLookup, Option<ResponseMatch>) {
    // What was found, and whether at another location code.
    let try_with_loc_fallback = |k: &ChannelKey| -> Option<(ResponseLookup, bool)> {
        if let Some(found) = lookup_for_key(conn, k, epoch_s) {
            return Some((found, false));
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
                    return Some((found, true));
                }
            }
        }
        None
    };

    if let Some((found, moved)) = try_with_loc_fallback(key) {
        let level = if moved {
            ResponseMatch::Location
        } else {
            ResponseMatch::Exact
        };
        return (found, Some(level));
    }

    // Horizontal component alias fallback (N <-> 1, E <-> 2) for sensors whose
    // RESP files label orthogonal horizontals as 1/2 while waveforms use N/E
    // (or vice versa, e.g. CWASN HH1/HH2 vs HHN/HHE).
    if let Some(alt_cha) = horizontal_alias(&key.cha) {
        let alt = ChannelKey {
            cha: alt_cha,
            ..key.clone()
        };
        if let Some((found, moved)) = try_with_loc_fallback(&alt) {
            let level = if moved {
                ResponseMatch::AliasLocation
            } else {
                ResponseMatch::Alias
            };
            return (found, Some(level));
        }
    }

    (ResponseLookup::NotFound, None)
}

/// Looks `nslc` up at `epoch_s` in the `temporary` and the `saved` epochs,
/// either store optional. A matched epoch beats spans out of range. Of two
/// matched epochs, the closer channel match wins (an exact one beats any
/// fallback), and at the same match the temporary one does. Without a
/// match, the spans of both stores, the temporary ones first. With no
/// temporary epochs this is the saved store's own lookup.
pub fn lookup_in_stores(
    temporary: Option<&ResponseStore>,
    saved: Option<&ResponseStore>,
    nslc: &Nslc,
    epoch_s: f64,
) -> ResponseHit {
    let none = || (ResponseLookup::NotFound, None);
    let (temp, temp_level) = temporary.map_or_else(none, |s| s.lookup_with_match(nslc, epoch_s));
    let (kept, kept_level) = saved.map_or_else(none, |s| s.lookup_with_match(nslc, epoch_s));
    let hit = |lookup, level, temporary| ResponseHit {
        lookup,
        level,
        temporary,
    };
    match (temp, kept) {
        (ResponseLookup::Matched(t), ResponseLookup::Matched(k)) => {
            if temp_level <= kept_level {
                hit(ResponseLookup::Matched(t), temp_level, true)
            } else {
                hit(ResponseLookup::Matched(k), kept_level, false)
            }
        }
        (ResponseLookup::Matched(t), _) => hit(ResponseLookup::Matched(t), temp_level, true),
        (_, ResponseLookup::Matched(k)) => hit(ResponseLookup::Matched(k), kept_level, false),
        (ResponseLookup::OutOfRange(mut spans), ResponseLookup::OutOfRange(more)) => {
            spans.extend(more);
            hit(ResponseLookup::OutOfRange(spans), None, false)
        }
        (ResponseLookup::OutOfRange(spans), ResponseLookup::NotFound)
        | (ResponseLookup::NotFound, ResponseLookup::OutOfRange(spans)) => {
            hit(ResponseLookup::OutOfRange(spans), None, false)
        }
        (ResponseLookup::NotFound, ResponseLookup::NotFound) => {
            hit(ResponseLookup::NotFound, None, false)
        }
    }
}

/// The summary of `saved` with the counts of `temporary` (when given), and
/// the revision a `responses` notice carries: the sum of both stores'
/// revisions. Each store's revision grows with each of its writes, so the
/// sum does with a write to either; a summary read after another one's
/// writes never carries a smaller revision than it, and two that carry the
/// same one read the same writes.
pub fn combined_summary_with_revision(
    saved: &ResponseStore,
    temporary: Option<&ResponseStore>,
) -> (ResponseInventorySummary, u64) {
    let (mut summary, revision) = saved.summary_with_revision();
    let Some(temporary) = temporary else {
        return (summary, revision);
    };
    let (temp, temp_revision) = temporary.summary_with_revision();
    summary.temporary_station_count = temp.station_count;
    summary.temporary_channel_count = temp.channel_count;
    summary.temporary_epoch_count = temp.epoch_count;
    summary.temporary_last_import = temp.last_import;
    (summary, revision.saturating_add(temp_revision))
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

/// The stores the free functions below use.
#[derive(Default)]
struct Installed {
    saved: Option<ResponseStore>,
    temporary: Option<ResponseStore>,
}

static INSTALLED: OnceLock<RwLock<Installed>> = OnceLock::new();

/// Held by unit tests that install a store, so they do not swap it under
/// each other.
#[cfg(test)]
pub(crate) static INSTALL_TEST_LOCK: Mutex<()> = Mutex::new(());

fn slot() -> &'static RwLock<Installed> {
    INSTALLED.get_or_init(|| RwLock::new(Installed::default()))
}

/// Makes `responses` the saved store the free functions below use. The
/// desktop shell installs [`crate::SharedState::responses`] once at setup
/// ([`crate::SharedState::install_responses`]), so every engine of the
/// process looks up and caches into the one table (docs/STATE.md, "Responses").
/// Installing again replaces it and uninstalls the temporary store, which
/// belonged with the previous one: install that again after this.
pub fn install_responses(responses: ResponseStore) {
    *slot().write().unwrap_or_else(PoisonError::into_inner) = Installed {
        saved: Some(responses),
        temporary: None,
    };
}

/// Makes `temporary` the temporary store the free functions below use,
/// beside the saved one [`install_responses`] installed.
pub fn install_temporary_responses(temporary: ResponseStore) {
    slot()
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .temporary = Some(temporary);
}

/// The saved store [`install_responses`] installed, if any.
pub fn installed_responses() -> Option<ResponseStore> {
    slot()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .saved
        .clone()
}

/// The temporary store [`install_temporary_responses`] installed, if any.
pub fn installed_temporary_responses() -> Option<ResponseStore> {
    slot()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .temporary
        .clone()
}

fn installed_or_err() -> Result<ResponseStore, String> {
    installed_responses().ok_or_else(|| "response store is not initialized".to_string())
}

fn installed_temporary_or_err() -> Result<ResponseStore, String> {
    installed_temporary_responses()
        .ok_or_else(|| "temporary response store is not initialized".to_string())
}

/// Imports files and/or directories into the installed store as `user`
/// epochs, replacing stored epochs with the same key. Returns
/// [`responses_summary`].
pub fn import_response_paths(paths: &[PathBuf]) -> Result<ResponseInventorySummary, String> {
    installed_or_err()?.import_paths(paths)?;
    Ok(responses_summary())
}

/// Imports files and/or directories as temporary epochs: kept in memory
/// until the process ends, never written to the saved store. Returns
/// [`responses_summary`], whose `temporary_last_import` has the counts.
pub fn import_temporary_response_paths(
    paths: &[PathBuf],
) -> Result<ResponseInventorySummary, String> {
    installed_temporary_or_err()?.import_paths(paths)?;
    Ok(responses_summary())
}

/// Looks up the active response epoch for `(nslc, epoch_s)` in the
/// installed stores ([`lookup_in_stores`]).
pub fn lookup_response(nslc: &Nslc, epoch_s: f64) -> ResponseLookup {
    lookup_response_hit(nslc, epoch_s).lookup
}

/// [`lookup_response`], with how its channel matched and whether the epoch
/// is a temporary one.
pub fn lookup_response_hit(nslc: &Nslc, epoch_s: f64) -> ResponseHit {
    let (saved, temporary) = {
        let installed = slot().read().unwrap_or_else(PoisonError::into_inner);
        (installed.saved.clone(), installed.temporary.clone())
    };
    lookup_in_stores(temporary.as_ref(), saved.as_ref(), nslc, epoch_s)
}

/// True when the installed stores hold an epoch of `nslc` in force at
/// `epoch_s`, temporary or saved.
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

/// The summary of the installed saved store with the counts of the
/// temporary one ([`combined_summary_with_revision`]); empty without a
/// saved store.
pub fn responses_summary() -> ResponseInventorySummary {
    let (saved, temporary) = {
        let installed = slot().read().unwrap_or_else(PoisonError::into_inner);
        (installed.saved.clone(), installed.temporary.clone())
    };
    saved
        .map(|s| combined_summary_with_revision(&s, temporary.as_ref()).0)
        .unwrap_or_default()
}

/// Searches the installed saved store.
pub fn query_responses(filter: &str, limit: usize) -> Result<Vec<ResponseEpochEntry>, String> {
    match installed_responses() {
        Some(s) => s.query(filter, limit),
        None => Ok(Vec::new()),
    }
}

/// Searches the installed temporary store, as [`query_responses`] does the
/// saved one; every row says `temporary`.
pub fn query_temporary_responses(
    filter: &str,
    limit: usize,
) -> Result<Vec<ResponseEpochEntry>, String> {
    match installed_temporary_responses() {
        Some(s) => s.query(filter, limit),
        None => Ok(Vec::new()),
    }
}

/// Deletes one epoch from the installed saved store.
pub fn delete_response_epoch(
    net: &str,
    sta: &str,
    loc: &str,
    cha: &str,
    start_ms: i64,
) -> Result<ResponseInventorySummary, String> {
    installed_or_err()?.delete_epoch(net, sta, loc, cha, start_ms)?;
    Ok(responses_summary())
}

/// Deletes one temporary epoch; the saved store is not touched.
pub fn delete_temporary_response_epoch(
    net: &str,
    sta: &str,
    loc: &str,
    cha: &str,
    start_ms: i64,
) -> Result<ResponseInventorySummary, String> {
    installed_temporary_or_err()?.delete_epoch(net, sta, loc, cha, start_ms)?;
    Ok(responses_summary())
}

/// Removes every epoch from the installed saved store; the temporary ones
/// stay.
pub fn clear_responses() -> Result<ResponseInventorySummary, String> {
    installed_or_err()?.clear()?;
    Ok(responses_summary())
}

/// Removes every temporary epoch; the saved store is not touched.
pub fn clear_temporary_responses() -> Result<ResponseInventorySummary, String> {
    installed_temporary_or_err()?.clear()?;
    Ok(responses_summary())
}

/// Saves one temporary epoch into the saved store
/// ([`ResponseStore::promote_epoch_into`]).
pub fn save_temporary_response_epoch(
    net: &str,
    sta: &str,
    loc: &str,
    cha: &str,
    start_ms: i64,
) -> Result<ResponseInventorySummary, String> {
    let saved = installed_or_err()?;
    installed_temporary_or_err()?.promote_epoch_into(&saved, net, sta, loc, cha, start_ms)?;
    Ok(responses_summary())
}

/// Saves every temporary epoch into the saved store
/// ([`ResponseStore::promote_all_into`]).
pub fn save_temporary_responses() -> Result<ResponseInventorySummary, String> {
    let saved = installed_or_err()?;
    installed_temporary_or_err()?.promote_all_into(&saved)?;
    Ok(responses_summary())
}
