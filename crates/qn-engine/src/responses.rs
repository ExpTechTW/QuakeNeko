//! SQLite-backed local instrument response store (`<data_dir>/responses.db`).
//!
//! Parses and indexes time-bounded instrument responses from:
//! - **SEED RESP** (`RESP.*`, `*.resp`, rdseed / GDMS `output=RESP`)
//! - **SeisComP3 XML** (`sc3ml` `<seiscomp><Inventory>`)
//! - **FDSN StationXML** (`<FDSNStationXML>`)
//!
//! Every epoch retains its exact `[start, end]` validity window keyed by
//! `(net, sta, loc, cha, start_ms)`. Importing files or directories upserts into
//! SQLite so duplicate epochs (even from different filenames or formats) are
//! cleanly overwritten while distinct historical time ranges are preserved.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use num_complex::Complex64;
use qn_core::Nslc;
use qn_dsp::{FirSymmetry, RespDecimation, RespEpoch, RespFilter, RespFir, RespPaz, RespStage};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// SQLite database file stored inside the app's data directory.
pub const RESPONSES_DB_FILENAME: &str = "responses.db";

/// Counts from the most recent import operation.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ResponseImportStats {
    pub files_scanned: usize,
    pub added: usize,
    pub replaced: usize,
    pub errors: Vec<String>,
}

/// Summary of the SQLite response store shown in Settings and Analysis windows.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ResponseInventorySummary {
    pub db_path: String,
    pub station_count: usize,
    pub channel_count: usize,
    pub epoch_count: usize,
    pub formats: Vec<String>,
    pub last_import: Option<ResponseImportStats>,
}

/// One searchable epoch row returned to the Settings management table.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResponseEpochEntry {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
    pub start_ms: i64,
    pub start: f64,
    pub end: Option<f64>,
    pub format: String,
    pub source_file: String,
    pub stage_count: usize,
    pub sensitivity: Option<f64>,
    pub input_units: String,
}

/// Time validity window of an available epoch (used when a channel exists at other times).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResponseEpochSpan {
    pub start: f64,
    pub end: Option<f64>,
    pub source_file: String,
    pub format: String,
}

/// Result of looking up a channel's instrument response at a specific UTC timestamp.
#[derive(Clone, Debug)]
pub enum ResponseLookup {
    Matched(RespEpoch),
    OutOfRange(Vec<ResponseEpochSpan>),
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ChannelKey {
    net: String,
    sta: String,
    loc: String,
    cha: String,
}

impl ChannelKey {
    fn from_parts(net: &str, sta: &str, loc: &str, cha: &str) -> Self {
        Self {
            net: net.trim().to_ascii_uppercase(),
            sta: sta.trim().to_ascii_uppercase(),
            loc: normalize_loc(loc),
            cha: cha.trim().to_ascii_uppercase(),
        }
    }

    fn from_nslc(n: &Nslc) -> Self {
        Self::from_parts(&n.net, &n.sta, &n.loc, &n.cha)
    }
}

fn normalize_loc(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || t == "--" || t == "??" {
        String::new()
    } else {
        t.to_ascii_uppercase()
    }
}

/// Maps orthogonal horizontal component suffixes `N <-> 1` and `E <-> 2` so
/// waveforms labeled `HHN/HHE` still match `HH1/HH2` responses (and vice versa).
fn horizontal_alias(cha: &str) -> Option<String> {
    let bytes = cha.as_bytes();
    if bytes.len() != 3 {
        return None;
    }
    let alt = match bytes[2] {
        b'N' => '1',
        b'1' => 'N',
        b'E' => '2',
        b'2' => 'E',
        _ => return None,
    };
    let mut out = String::with_capacity(3);
    out.push_str(&cha[..2]);
    out.push(alt);
    Some(out)
}

fn epoch_to_ms(sec: f64) -> i64 {
    (sec * 1000.0).round() as i64
}

fn now_unix_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// SQLite-backed store of parsed instrument response epochs.
pub struct ResponseStore {
    db_path: PathBuf,
    conn: Mutex<Connection>,
    last_import: Mutex<Option<ResponseImportStats>>,
}

impl ResponseStore {
    /// Opens (or creates) the SQLite response database at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create response db dir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("open response db {}: {e}", db_path.display()))?;
        init_schema(&conn)?;
        Ok(Self {
            db_path: db_path.to_path_buf(),
            conn: Mutex::new(conn),
            last_import: Mutex::new(None),
        })
    }

    /// Opens an in-memory SQLite database (for tests).
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("open memory db: {e}"))?;
        init_schema(&conn)?;
        Ok(Self {
            db_path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
            last_import: Mutex::new(None),
        })
    }

    /// Parses all given files/directories (recursively) and upserts epochs into SQLite.
    /// Duplicate `(net, sta, loc, cha, start_ms)` rows are overwritten.
    pub fn import_paths(&self, paths: &[PathBuf]) -> Result<ResponseInventorySummary, String> {
        let mut files: Vec<(PathBuf, String)> = Vec::new();
        for src in paths {
            if !src.exists() {
                continue;
            }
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

        // Parse files in parallel across cores before writing in one SQLite transaction.
        let parsed: Vec<(String, Result<Vec<RespEpoch>, String>)> = files
            .par_iter()
            .map(|(path, label)| {
                let res = parse_response_file(path, label);
                (label.clone(), res)
            })
            .collect();

        let mut stats = ResponseImportStats {
            files_scanned: files.len(),
            ..Default::default()
        };
        let now = now_unix_s();

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "response db lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin response import transaction: {e}"))?;
        {
            let mut exists_stmt = tx
                .prepare_cached(
                    "SELECT 1 FROM response_epochs \
                     WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5",
                )
                .map_err(|e| format!("prepare exists query: {e}"))?;
            let mut upsert_stmt = tx
                .prepare_cached(
                    "INSERT INTO response_epochs (\
                        net, sta, loc, cha, start_ms, end_ms, start_s, end_s, \
                        format, source_file, stage_count, sensitivity, input_units, \
                        epoch_json, updated_at\
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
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
                        updated_at = excluded.updated_at",
                )
                .map_err(|e| format!("prepare upsert query: {e}"))?;

            for (label, res) in parsed {
                match res {
                    Ok(epochs) => {
                        for mut ep in epochs {
                            let key = ChannelKey::from_parts(&ep.net, &ep.sta, &ep.loc, &ep.cha);
                            ep.net = key.net;
                            ep.sta = key.sta;
                            ep.loc = key.loc;
                            ep.cha = key.cha;
                            let start_ms = epoch_to_ms(ep.start);
                            let end_ms = ep.end.map(epoch_to_ms);
                            let sens = ep.overall_sensitivity();
                            let sensitivity = (sens.is_finite() && sens != 0.0).then_some(sens);
                            let input_units = ep
                                .stages
                                .first()
                                .map(|s| s.input_units.clone())
                                .unwrap_or_default();
                            let Ok(json) = serde_json::to_string(&ep) else {
                                stats
                                    .errors
                                    .push(format!("{label}: serialize epoch failed"));
                                continue;
                            };
                            let existed = exists_stmt
                                .query_row(
                                    params![ep.net, ep.sta, ep.loc, ep.cha, start_ms],
                                    |_| Ok(()),
                                )
                                .optional()
                                .map_err(|e| format!("check existing epoch: {e}"))?
                                .is_some();
                            upsert_stmt
                                .execute(params![
                                    ep.net,
                                    ep.sta,
                                    ep.loc,
                                    ep.cha,
                                    start_ms,
                                    end_ms,
                                    ep.start,
                                    ep.end,
                                    ep.format,
                                    ep.source_file,
                                    ep.stages.len() as i64,
                                    sensitivity,
                                    input_units,
                                    json,
                                    now
                                ])
                                .map_err(|e| format!("upsert response epoch: {e}"))?;
                            if existed {
                                stats.replaced += 1;
                            } else {
                                stats.added += 1;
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
        }
        tx.commit()
            .map_err(|e| format!("commit response import transaction: {e}"))?;
        drop(conn);

        if let Ok(mut guard) = self.last_import.lock() {
            *guard = Some(stats);
        }
        Ok(self.summary())
    }

    /// Inserts parsed epochs into SQLite. When `overwrite` is `false` (used for
    /// automatic FDSN StationXML caching), existing user-imported epochs with the
    /// same `(net, sta, loc, cha, start_ms)` are preserved.
    pub fn insert_epochs(&self, epochs: Vec<RespEpoch>, overwrite: bool) -> Result<usize, String> {
        if epochs.is_empty() {
            return Ok(0);
        }
        let now = now_unix_s();
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "response db lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin response insert transaction: {e}"))?;
        let sql = if overwrite {
            "INSERT INTO response_epochs (\
                net, sta, loc, cha, start_ms, end_ms, start_s, end_s, \
                format, source_file, stage_count, sensitivity, input_units, \
                epoch_json, updated_at\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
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
                updated_at = excluded.updated_at"
        } else {
            "INSERT OR IGNORE INTO response_epochs (\
                net, sta, loc, cha, start_ms, end_ms, start_s, end_s, \
                format, source_file, stage_count, sensitivity, input_units, \
                epoch_json, updated_at\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"
        };
        let mut written = 0usize;
        {
            let mut stmt = tx
                .prepare_cached(sql)
                .map_err(|e| format!("prepare insert response epoch: {e}"))?;
            for mut ep in epochs {
                let key = ChannelKey::from_parts(&ep.net, &ep.sta, &ep.loc, &ep.cha);
                ep.net = key.net;
                ep.sta = key.sta;
                ep.loc = key.loc;
                ep.cha = key.cha;
                let start_ms = epoch_to_ms(ep.start);
                let end_ms = ep.end.map(epoch_to_ms);
                let sens = ep.overall_sensitivity();
                let sensitivity = (sens.is_finite() && sens != 0.0).then_some(sens);
                let input_units = ep
                    .stages
                    .first()
                    .map(|s| s.input_units.clone())
                    .unwrap_or_default();
                let Ok(json) = serde_json::to_string(&ep) else {
                    continue;
                };
                let changed = stmt
                    .execute(params![
                        ep.net,
                        ep.sta,
                        ep.loc,
                        ep.cha,
                        start_ms,
                        end_ms,
                        ep.start,
                        ep.end,
                        ep.format,
                        ep.source_file,
                        ep.stages.len() as i64,
                        sensitivity,
                        input_units,
                        json,
                        now
                    ])
                    .map_err(|e| format!("insert response epoch: {e}"))?;
                written += changed;
            }
        }
        tx.commit()
            .map_err(|e| format!("commit response insert transaction: {e}"))?;
        Ok(written)
    }

    /// Looks up the active response epoch for `(nslc, epoch_s)`.
    pub fn lookup(&self, nslc: &Nslc, epoch_s: f64) -> ResponseLookup {
        let key = ChannelKey::from_nslc(nslc);
        let Ok(conn) = self.conn.lock() else {
            return ResponseLookup::NotFound;
        };

        let try_with_loc_fallback = |k: &ChannelKey| -> Option<ResponseLookup> {
            if let Some(found) = lookup_for_key(&conn, k, epoch_s) {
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
                    if let Some(found) = lookup_for_key(&conn, &fallback, epoch_s) {
                        return Some(found);
                    }
                }
            }
            None
        };

        if let Some(found) = try_with_loc_fallback(&key) {
            return found;
        }

        // Horizontal component alias fallback (N <-> 1, E <-> 2) for sensors whose
        // RESP files label orthogonal horizontals as 1/2 while waveforms use N/E
        // (or vice versa, e.g. CWASN HH1/HH2 vs HHN/HHE).
        if let Some(alt_cha) = horizontal_alias(&key.cha) {
            let alt = ChannelKey {
                cha: alt_cha,
                ..key
            };
            if let Some(found) = try_with_loc_fallback(&alt) {
                return found;
            }
        }

        ResponseLookup::NotFound
    }

    /// Searches stored response epochs by free-text tokens (network, station,
    /// channel, format, or source file name).
    pub fn query(&self, filter: &str, limit: usize) -> Result<Vec<ResponseEpochEntry>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "response db lock poisoned".to_string())?;
        let tokens: Vec<String> = filter
            .split_whitespace()
            .map(|t| t.trim().to_ascii_uppercase())
            .filter(|t| !t.is_empty())
            .collect();
        let cap = limit.clamp(1, 500) as i64;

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

        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare response query: {e}"))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_values.iter()), |row| {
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
                    stage_count: row.get::<_, i64>(9)?.max(0) as usize,
                    sensitivity: row.get(10)?,
                    input_units: row.get(11)?,
                })
            })
            .map_err(|e| format!("query responses: {e}"))?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| format!("read response row: {e}"))?);
        }
        Ok(out)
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
        let conn = self
            .conn
            .lock()
            .map_err(|_| "response db lock poisoned".to_string())?;
        conn.execute(
            "DELETE FROM response_epochs \
             WHERE net = ?1 AND sta = ?2 AND loc = ?3 AND cha = ?4 AND start_ms = ?5",
            params![key.net, key.sta, key.loc, key.cha, start_ms],
        )
        .map_err(|e| format!("delete response epoch: {e}"))?;
        drop(conn);
        Ok(self.summary())
    }

    /// Removes all imported response epochs from SQLite and compacts the file.
    pub fn clear(&self) -> Result<ResponseInventorySummary, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "response db lock poisoned".to_string())?;
        conn.execute("DELETE FROM response_epochs", [])
            .map_err(|e| format!("clear response_epochs: {e}"))?;
        let _ = conn.execute_batch("VACUUM;");
        drop(conn);
        if let Ok(mut guard) = self.last_import.lock() {
            *guard = None;
        }
        Ok(self.summary())
    }

    /// Returns aggregate counts and metadata for the SQLite response store.
    pub fn summary(&self) -> ResponseInventorySummary {
        let mut out = ResponseInventorySummary {
            db_path: self.db_path.display().to_string(),
            last_import: self.last_import.lock().ok().and_then(|g| g.clone()),
            ..Default::default()
        };
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        if let Ok((epochs, channels, stations)) = conn.query_row(
            "SELECT COUNT(*), \
                    COUNT(DISTINCT net || '.' || sta || '.' || loc || '.' || cha), \
                    COUNT(DISTINCT net || '.' || sta) \
             FROM response_epochs",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?.max(0) as usize,
                    row.get::<_, i64>(1)?.max(0) as usize,
                    row.get::<_, i64>(2)?.max(0) as usize,
                ))
            },
        ) {
            out.epoch_count = epochs;
            out.channel_count = channels;
            out.station_count = stations;
        }
        if let Ok(mut stmt) =
            conn.prepare_cached("SELECT DISTINCT format FROM response_epochs ORDER BY format ASC")
            && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0))
        {
            out.formats = rows.flatten().collect();
        }
        out
    }
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS response_epochs (
             net TEXT NOT NULL,
             sta TEXT NOT NULL,
             loc TEXT NOT NULL,
             cha TEXT NOT NULL,
             start_ms INTEGER NOT NULL,
             end_ms INTEGER,
             start_s REAL NOT NULL,
             end_s REAL,
             format TEXT NOT NULL,
             source_file TEXT NOT NULL,
             stage_count INTEGER NOT NULL,
             sensitivity REAL,
             input_units TEXT NOT NULL,
             epoch_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (net, sta, loc, cha, start_ms)
         );
         CREATE INDEX IF NOT EXISTS idx_response_epochs_nslc_start
             ON response_epochs (net, sta, loc, cha, start_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_response_epochs_nsc
             ON response_epochs (net, sta, cha);",
    )
    .map_err(|e| format!("init response db schema: {e}"))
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

fn parse_response_file(path: &Path, label: &str) -> Result<Vec<RespEpoch>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read error: {e}"))?;
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(Vec::new());
    };
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if is_seiscomp_xml(trimmed) {
        parse_seiscomp_xml(trimmed, label)
    } else if is_station_xml(trimmed) {
        parse_stationxml_responses(trimmed, label)
    } else if is_seed_resp(trimmed) {
        parse_seed_resp(trimmed, label)
    } else {
        Ok(Vec::new())
    }
}

fn collect_files_with_labels(
    root: &Path,
    dir: &Path,
    root_name: &str,
    out: &mut Vec<(PathBuf, String)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_files_with_labels(root, &path, root_name, out);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            let label = if root_name.is_empty() {
                rel
            } else {
                format!("{root_name}/{rel}")
            };
            out.push((path, label));
        }
    }
}

static STORE: OnceLock<RwLock<Option<Arc<ResponseStore>>>> = OnceLock::new();

fn global_slot() -> &'static RwLock<Option<Arc<ResponseStore>>> {
    STORE.get_or_init(|| RwLock::new(None))
}

fn active_store() -> Option<Arc<ResponseStore>> {
    global_slot().read().ok().and_then(|g| g.clone())
}

/// Initializes the global SQLite response database at `db_path`.
pub fn init_responses_db(db_path: &Path) -> Result<ResponseInventorySummary, String> {
    let store = Arc::new(ResponseStore::open(db_path)?);
    let summary = store.summary();
    log::info!(
        "responses: opened sqlite store {} ({} station(s), {} channel(s), {} epoch(s))",
        db_path.display(),
        summary.station_count,
        summary.channel_count,
        summary.epoch_count,
    );
    if let Ok(mut guard) = global_slot().write() {
        *guard = Some(store);
    }
    Ok(summary)
}

/// Imports files and/or directories directly into the SQLite response store,
/// overwriting duplicate `(net, sta, loc, cha, start_ms)` epochs.
pub fn import_response_paths(
    db_path: &Path,
    paths: &[PathBuf],
) -> Result<ResponseInventorySummary, String> {
    let store = match active_store() {
        Some(s) if s.db_path == db_path => s,
        _ => {
            let _ = init_responses_db(db_path)?;
            active_store().ok_or_else(|| "response store unavailable".to_string())?
        }
    };
    store.import_paths(paths)
}

/// Looks up the active response epoch for `(nslc, epoch_s)` in SQLite.
pub fn lookup_response(nslc: &Nslc, epoch_s: f64) -> ResponseLookup {
    active_store()
        .map(|s| s.lookup(nslc, epoch_s))
        .unwrap_or(ResponseLookup::NotFound)
}

/// Returns true if SQLite already holds an active response epoch for `(nslc, epoch_s)`.
pub fn has_response_at(nslc: &Nslc, epoch_s: f64) -> bool {
    matches!(lookup_response(nslc, epoch_s), ResponseLookup::Matched(_))
}

/// Parses an FDSN StationXML (`level=response`) payload and caches any new
/// multi-stage epochs into SQLite without overwriting manually imported epochs.
pub fn import_stationxml_str(xml: &str, source_label: &str) -> Result<usize, String> {
    let epochs = parse_stationxml_responses(xml, source_label)?;
    if epochs.is_empty() {
        return Ok(0);
    }
    let Some(store) = active_store() else {
        return Ok(0);
    };
    store.insert_epochs(epochs, false)
}

/// Returns the summary of the SQLite response store.
pub fn responses_summary() -> ResponseInventorySummary {
    active_store().map(|s| s.summary()).unwrap_or_default()
}

/// Searches stored response epochs in SQLite.
pub fn query_responses(filter: &str, limit: usize) -> Result<Vec<ResponseEpochEntry>, String> {
    match active_store() {
        Some(s) => s.query(filter, limit),
        None => Ok(Vec::new()),
    }
}

/// Deletes a single response epoch from SQLite.
pub fn delete_response_epoch(
    net: &str,
    sta: &str,
    loc: &str,
    cha: &str,
    start_ms: i64,
) -> Result<ResponseInventorySummary, String> {
    let store = active_store().ok_or_else(|| "response store is not initialized".to_string())?;
    store.delete_epoch(net, sta, loc, cha, start_ms)
}

/// Clears all response epochs from SQLite.
pub fn clear_responses() -> Result<ResponseInventorySummary, String> {
    let store = active_store().ok_or_else(|| "response store is not initialized".to_string())?;
    store.clear()
}

// ---------------------------------------------------------------------------
// Format detection
// ---------------------------------------------------------------------------

fn is_seiscomp_xml(text: &str) -> bool {
    let head = &text[..text.len().min(1024)];
    head.contains("<seiscomp")
}

fn is_station_xml(text: &str) -> bool {
    let head = &text[..text.len().min(1024)];
    head.contains("<FDSNStationXML")
}

fn is_seed_resp(text: &str) -> bool {
    text.lines()
        .take(80)
        .any(|l| l.starts_with("B050F") || l.starts_with("B052F"))
}

// ---------------------------------------------------------------------------
// 1. SEED RESP parser (B050, B052, B053, B054, B057, B058, B061)
// ---------------------------------------------------------------------------

struct Blockette {
    kind: String,
    fields: HashMap<String, Vec<String>>,
}

fn parse_blockette_line(line: &str) -> Option<(String, String, String)> {
    let b = line.as_bytes();
    if b.len() < 9 || b[0] != b'B' || b[4] != b'F' {
        return None;
    }
    let kind = &line[1..4];
    if !kind.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = &line[4..];
    let ws = rest.find(|c: char| c.is_ascii_whitespace())?;
    let field = &rest[..ws];
    let value = rest[ws..].trim_start();
    Some((kind.to_string(), field.to_string(), value.to_string()))
}

fn split_blockettes(text: &str) -> Vec<Blockette> {
    let mut out: Vec<Blockette> = Vec::new();
    for line in text.lines() {
        let Some((kind, field, rest)) = parse_blockette_line(line) else {
            continue;
        };
        let start_new = out
            .last()
            .is_none_or(|cur| cur.kind != kind || field == "F03");
        if start_new {
            out.push(Blockette {
                kind,
                fields: HashMap::new(),
            });
        }
        out.last_mut()
            .unwrap()
            .fields
            .entry(field)
            .or_default()
            .push(rest);
    }
    out
}

fn resp_field(b: &Blockette, code: &str) -> Result<String, String> {
    let raw = b
        .fields
        .get(code)
        .and_then(|v| v.first())
        .ok_or_else(|| format!("B{} missing {}", b.kind, code))?;
    Ok(match raw.find(':') {
        Some(i) => raw[i + 1..].trim().to_string(),
        None => raw.trim().to_string(),
    })
}

fn resp_f64(b: &Blockette, code: &str) -> Result<f64, String> {
    let s = resp_field(b, code)?;
    let tok = s.split_whitespace().next().unwrap_or("");
    tok.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("B{}{code} invalid number {s:?}", b.kind))
}

fn resp_unit(b: &Blockette, code: &str) -> Result<String, String> {
    let s = resp_field(b, code)?;
    Ok(s.split(" - ")
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase())
}

fn resp_rows(b: &Blockette, code: &str, expected: usize) -> Result<Vec<Vec<f64>>, String> {
    if expected == 0 {
        return Ok(Vec::new());
    }
    let lines = b.fields.get(code).map(Vec::as_slice).unwrap_or(&[]);
    if lines.len() != expected {
        return Err(format!(
            "B{}{code}: expected {expected} rows, got {}",
            b.kind,
            lines.len()
        ));
    }
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let vals: Vec<f64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|tok| tok.parse::<f64>().ok())
            .collect();
        out.push(vals);
    }
    Ok(out)
}

/// Parses SEED RESP date `"2020,163,00:00:00.0000"` → UTC Unix epoch seconds; `"No Ending Time"` → `None`.
fn parse_resp_date(raw: &str) -> Result<Option<f64>, String> {
    let t = raw.trim();
    if t.is_empty() || t.to_ascii_lowercase().contains("no ending time") {
        return Ok(None);
    }
    let parts: Vec<&str> = t.split(',').collect();
    if parts.len() < 2 {
        return Err(format!("invalid RESP date {raw:?}"));
    }
    let year: i32 = parts[0]
        .trim()
        .parse()
        .map_err(|_| format!("invalid RESP year in {raw:?}"))?;
    let doy: u32 = parts[1]
        .trim()
        .parse()
        .map_err(|_| format!("invalid RESP DOY in {raw:?}"))?;
    let date = NaiveDate::from_yo_opt(year, doy)
        .ok_or_else(|| format!("invalid RESP year/DOY {year},{doy}"))?;
    let (h, m, s_f64) = if let Some(hms) = parts.get(2) {
        let tparts: Vec<&str> = hms.trim().split(':').collect();
        let h: u32 = tparts.first().and_then(|v| v.parse().ok()).unwrap_or(0);
        let m: u32 = tparts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        let s: f64 = tparts.get(2).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        (h, m, s)
    } else {
        (0, 0, 0.0)
    };
    let sec = s_f64.floor() as u32;
    let nanos = ((s_f64 - sec as f64) * 1e9)
        .round()
        .clamp(0.0, 999_999_999.0) as u32;
    let time =
        NaiveTime::from_hms_nano_opt(h.min(23), m.min(59), sec.min(59), nanos).unwrap_or_default();
    let dt = Utc.from_utc_datetime(&NaiveDateTime::new(date, time));
    Ok(Some(
        dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9,
    ))
}

/// Parses a SEED RESP text file containing one or more channel epochs.
pub fn parse_seed_resp(text: &str, source_file: &str) -> Result<Vec<RespEpoch>, String> {
    let mut epochs: Vec<RespEpoch> = Vec::new();
    let mut current: Option<RespEpoch> = None;
    let mut stage_map: BTreeMap<u32, RespStage> = BTreeMap::new();

    let finish = |cur: &mut Option<RespEpoch>,
                  stages: &mut BTreeMap<u32, RespStage>,
                  out: &mut Vec<RespEpoch>| {
        if let Some(mut ep) = cur.take() {
            ep.stages = std::mem::take(stages).into_values().collect();
            if !ep.stages.is_empty() && !ep.sta.is_empty() && !ep.cha.is_empty() {
                out.push(ep);
            }
        }
    };

    for b in split_blockettes(text) {
        match b.kind.as_str() {
            "050" => {
                finish(&mut current, &mut stage_map, &mut epochs);
                current = Some(RespEpoch {
                    net: resp_field(&b, "F16")?,
                    sta: resp_field(&b, "F03")?,
                    loc: String::new(),
                    cha: String::new(),
                    start: 0.0,
                    end: None,
                    stages: Vec::new(),
                    sensitivity: None,
                    source_file: source_file.to_string(),
                    format: "SEED RESP".to_string(),
                });
            }
            "052" => {
                let ep = current
                    .as_mut()
                    .ok_or_else(|| "B052 before B050".to_string())?;
                ep.loc = normalize_loc(&resp_field(&b, "F03")?);
                ep.cha = resp_field(&b, "F04")?;
                ep.start = parse_resp_date(&resp_field(&b, "F22")?)?
                    .ok_or_else(|| "RESP epoch missing start date".to_string())?;
                ep.end = parse_resp_date(&resp_field(&b, "F23")?)?;
            }
            "053" => {
                let kind_ch = resp_field(&b, "F03")?.chars().next().unwrap_or('?');
                if kind_ch != 'A' && kind_ch != 'B' {
                    return Err(format!("unsupported B053 transfer function '{kind_ch}'"));
                }
                let seq = resp_f64(&b, "F04")? as u32;
                let n_z = resp_f64(&b, "F09")? as usize;
                let n_p = resp_f64(&b, "F14")? as usize;
                let zeros = resp_rows(&b, "F10-13", n_z)?
                    .into_iter()
                    .filter(|r| r.len() >= 2)
                    .map(|r| Complex64::new(r[0], r[1]))
                    .collect();
                let poles = resp_rows(&b, "F15-18", n_p)?
                    .into_iter()
                    .filter(|r| r.len() >= 2)
                    .map(|r| Complex64::new(r[0], r[1]))
                    .collect();
                let stage = stage_map.entry(seq).or_insert_with(|| RespStage {
                    sequence: seq,
                    input_units: String::new(),
                    output_units: String::new(),
                    filter: None,
                    decimation: None,
                    gain: None,
                });
                stage.input_units = resp_unit(&b, "F05")?;
                stage.output_units = resp_unit(&b, "F06")?;
                stage.filter = Some(RespFilter::Paz(RespPaz {
                    laplace_hz: kind_ch == 'B',
                    a0: resp_f64(&b, "F07")?,
                    a0_freq: resp_f64(&b, "F08")?,
                    zeros,
                    poles,
                }));
            }
            "054" => {
                let kind_ch = resp_field(&b, "F03")?.chars().next().unwrap_or('?');
                if kind_ch != 'D' {
                    return Err(format!("unsupported B054 type '{kind_ch}'"));
                }
                let n_den = resp_f64(&b, "F10")? as usize;
                if n_den != 0 {
                    return Err("unsupported IIR B054 (non-zero denominators)".into());
                }
                let seq = resp_f64(&b, "F04")? as u32;
                let n_num = resp_f64(&b, "F07")? as usize;
                let coeffs: Vec<f64> = resp_rows(&b, "F08-09", n_num)?
                    .into_iter()
                    .filter_map(|r| r.first().copied())
                    .collect();
                let stage = stage_map.entry(seq).or_insert_with(|| RespStage {
                    sequence: seq,
                    input_units: String::new(),
                    output_units: String::new(),
                    filter: None,
                    decimation: None,
                    gain: None,
                });
                stage.input_units = resp_unit(&b, "F05")?;
                stage.output_units = resp_unit(&b, "F06")?;
                match &mut stage.filter {
                    Some(RespFilter::Fir(f)) if f.symmetry == FirSymmetry::Asym => {
                        f.coeffs.extend(coeffs);
                    }
                    _ => {
                        stage.filter = Some(RespFilter::Fir(RespFir {
                            symmetry: FirSymmetry::Asym,
                            coeffs,
                        }));
                    }
                }
            }
            "061" => {
                let code = resp_field(&b, "F05")?.chars().next().unwrap_or('?');
                let symmetry = match code {
                    'A' => FirSymmetry::Asym,
                    'B' => FirSymmetry::Sym1,
                    'C' => FirSymmetry::Sym2,
                    _ => return Err(format!("invalid B061 symmetry '{code}'")),
                };
                let seq = resp_f64(&b, "F03")? as u32;
                let n_c = resp_f64(&b, "F08")? as usize;
                let coeffs: Vec<f64> = resp_rows(&b, "F09", n_c)?
                    .into_iter()
                    .filter_map(|r| r.first().copied())
                    .collect();
                let stage = stage_map.entry(seq).or_insert_with(|| RespStage {
                    sequence: seq,
                    input_units: String::new(),
                    output_units: String::new(),
                    filter: None,
                    decimation: None,
                    gain: None,
                });
                stage.input_units = resp_unit(&b, "F06")?;
                stage.output_units = resp_unit(&b, "F07")?;
                match &mut stage.filter {
                    Some(RespFilter::Fir(f)) if f.symmetry == symmetry => {
                        f.coeffs.extend(coeffs);
                    }
                    _ => {
                        stage.filter = Some(RespFilter::Fir(RespFir { symmetry, coeffs }));
                    }
                }
            }
            "057" => {
                let seq = resp_f64(&b, "F03")? as u32;
                let stage = stage_map.entry(seq).or_insert_with(|| RespStage {
                    sequence: seq,
                    input_units: String::new(),
                    output_units: String::new(),
                    filter: None,
                    decimation: None,
                    gain: None,
                });
                stage.decimation = Some(RespDecimation {
                    input_sample_rate: resp_f64(&b, "F04")?,
                    factor: resp_f64(&b, "F05")? as u32,
                    offset: resp_f64(&b, "F06")? as i32,
                    estimated_delay: resp_f64(&b, "F07")?,
                    correction_applied: resp_f64(&b, "F08")?,
                });
            }
            "058" => {
                let seq = resp_f64(&b, "F03")? as u32;
                let gain = resp_f64(&b, "F04")?;
                let freq = resp_f64(&b, "F05")?;
                if seq == 0 {
                    if let Some(ep) = current.as_mut() {
                        ep.sensitivity = Some((gain, freq));
                    }
                } else {
                    let stage = stage_map.entry(seq).or_insert_with(|| RespStage {
                        sequence: seq,
                        input_units: String::new(),
                        output_units: String::new(),
                        filter: None,
                        decimation: None,
                        gain: None,
                    });
                    stage.gain = Some((gain, freq));
                }
            }
            _ => {}
        }
    }
    finish(&mut current, &mut stage_map, &mut epochs);
    Ok(epochs)
}

// ---------------------------------------------------------------------------
// 2. SeisComP3 XML (`sc3ml`) parser
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Sc3Sensor {
    response_id: String,
    unit: String,
}

#[derive(Default)]
struct Sc3Datalogger {
    gain: f64,
}

#[derive(Default)]
struct Sc3Paz {
    kind: char,
    gain: f64,
    gain_freq: f64,
    norm_factor: f64,
    norm_freq: f64,
    zeros: Vec<Complex64>,
    poles: Vec<Complex64>,
}

#[derive(Default)]
struct Sc3Stream {
    net: String,
    sta: String,
    loc: String,
    cha: String,
    sensor_id: String,
    datalogger_id: String,
    start: f64,
    end: Option<f64>,
    gain: Option<f64>,
    gain_freq: Option<f64>,
    gain_unit: String,
}

fn parse_iso_utc(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
        return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9);
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.fZ",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(t, fmt) {
            let dt = Utc.from_utc_datetime(&ndt);
            return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9);
        }
    }
    None
}

fn parse_complex_pairs(raw: &str) -> Vec<Complex64> {
    let mut out = Vec::new();
    for chunk in raw.split(')') {
        let Some(open) = chunk.find('(') else {
            continue;
        };
        let inside = &chunk[open + 1..];
        let mut parts = inside.split(',');
        let re = parts.next().and_then(|s| s.trim().parse::<f64>().ok());
        let im = parts.next().and_then(|s| s.trim().parse::<f64>().ok());
        if let (Some(r), Some(i)) = (re, im) {
            out.push(Complex64::new(r, i));
        }
    }
    out
}

fn xml_attr(e: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name {
            return String::from_utf8(attr.value.into_owned()).ok();
        }
    }
    None
}

fn local_name(bytes: &[u8]) -> &str {
    let s = std::str::from_utf8(bytes).unwrap_or("");
    s.rsplit(':').next().unwrap_or(s)
}

/// Parses a SeisComP3 inventory XML (`<seiscomp><Inventory>`) into `RespEpoch`s.
pub fn parse_seiscomp_xml(text: &str, source_file: &str) -> Result<Vec<RespEpoch>, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);

    let mut sensors: HashMap<String, Sc3Sensor> = HashMap::new();
    let mut dataloggers: HashMap<String, Sc3Datalogger> = HashMap::new();
    let mut pazes: HashMap<String, Sc3Paz> = HashMap::new();
    let mut streams: Vec<Sc3Stream> = Vec::new();

    let mut cur_sensor: Option<(String, Sc3Sensor)> = None;
    let mut cur_dl: Option<(String, Sc3Datalogger)> = None;
    let mut cur_paz: Option<(String, Sc3Paz)> = None;
    let mut cur_net = String::new();
    let mut cur_sta = String::new();
    let mut cur_loc = String::new();
    let mut cur_stream: Option<Sc3Stream> = None;
    let mut tag_stack: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "sensor" => {
                        let id = xml_attr(&e, b"publicID").unwrap_or_default();
                        let resp = xml_attr(&e, b"response").unwrap_or_default();
                        cur_sensor = Some((
                            id,
                            Sc3Sensor {
                                response_id: resp,
                                unit: String::new(),
                            },
                        ));
                    }
                    "datalogger" => {
                        let id = xml_attr(&e, b"publicID").unwrap_or_default();
                        cur_dl = Some((id, Sc3Datalogger { gain: 1.0 }));
                    }
                    "responsePAZ" => {
                        let id = xml_attr(&e, b"publicID").unwrap_or_default();
                        cur_paz = Some((
                            id,
                            Sc3Paz {
                                kind: 'A',
                                gain: 1.0,
                                gain_freq: 1.0,
                                norm_factor: 1.0,
                                norm_freq: 1.0,
                                zeros: Vec::new(),
                                poles: Vec::new(),
                            },
                        ));
                    }
                    "network" => {
                        cur_net = xml_attr(&e, b"code").unwrap_or_default();
                    }
                    "station" => {
                        cur_sta = xml_attr(&e, b"code").unwrap_or_default();
                    }
                    "sensorLocation" => {
                        cur_loc = normalize_loc(&xml_attr(&e, b"code").unwrap_or_default());
                    }
                    "stream" => {
                        cur_stream = Some(Sc3Stream {
                            net: cur_net.clone(),
                            sta: cur_sta.clone(),
                            loc: cur_loc.clone(),
                            cha: xml_attr(&e, b"code").unwrap_or_default(),
                            sensor_id: xml_attr(&e, b"sensor").unwrap_or_default(),
                            datalogger_id: xml_attr(&e, b"datalogger").unwrap_or_default(),
                            start: 0.0,
                            end: None,
                            gain: None,
                            gain_freq: None,
                            gain_unit: String::new(),
                        });
                    }
                    _ => {}
                }
                tag_stack.push(name);
            }
            Ok(Event::Text(t)) => {
                let val = t.decode().unwrap_or_default().trim().to_string();
                if val.is_empty() {
                    buf.clear();
                    continue;
                }
                let tag = tag_stack.last().map(String::as_str).unwrap_or("");
                if let Some((_, s)) = cur_sensor.as_mut() {
                    if tag == "unit" {
                        s.unit = val.to_ascii_uppercase();
                    }
                } else if let Some((_, dl)) = cur_dl.as_mut() {
                    if tag == "gain"
                        && let Ok(g) = val.parse::<f64>()
                    {
                        dl.gain = g;
                    }
                } else if let Some((_, p)) = cur_paz.as_mut() {
                    match tag {
                        "type" => p.kind = val.chars().next().unwrap_or('A'),
                        "gain" => {
                            if let Ok(g) = val.parse::<f64>() {
                                p.gain = g;
                            }
                        }
                        "gainFrequency" => {
                            if let Ok(f) = val.parse::<f64>() {
                                p.gain_freq = f;
                            }
                        }
                        "normalizationFactor" => {
                            if let Ok(a0) = val.parse::<f64>() {
                                p.norm_factor = a0;
                            }
                        }
                        "normalizationFrequency" => {
                            if let Ok(f) = val.parse::<f64>() {
                                p.norm_freq = f;
                            }
                        }
                        "zeros" => p.zeros = parse_complex_pairs(&val),
                        "poles" => p.poles = parse_complex_pairs(&val),
                        _ => {}
                    }
                } else if let Some(st) = cur_stream.as_mut() {
                    match tag {
                        "start" => {
                            if let Some(ts) = parse_iso_utc(&val) {
                                st.start = ts;
                            }
                        }
                        "end" => {
                            st.end = parse_iso_utc(&val);
                        }
                        "gain" => {
                            st.gain = val.parse::<f64>().ok();
                        }
                        "gainFrequency" => {
                            st.gain_freq = val.parse::<f64>().ok();
                        }
                        "gainUnit" => {
                            st.gain_unit = val.to_ascii_uppercase();
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                match name {
                    "sensor" => {
                        if let Some((id, s)) = cur_sensor.take() {
                            sensors.insert(id, s);
                        }
                    }
                    "datalogger" => {
                        if let Some((id, dl)) = cur_dl.take() {
                            dataloggers.insert(id, dl);
                        }
                    }
                    "responsePAZ" => {
                        if let Some((id, p)) = cur_paz.take() {
                            pazes.insert(id, p);
                        }
                    }
                    "stream" => {
                        if let Some(st) = cur_stream.take() {
                            streams.push(st);
                        }
                    }
                    _ => {}
                }
                tag_stack.pop();
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML parse error: {err}")),
            _ => {}
        }
        buf.clear();
    }

    let mut out = Vec::new();
    for st in streams {
        let sensor = sensors.get(&st.sensor_id);
        let dl = dataloggers.get(&st.datalogger_id);
        let paz = sensor.and_then(|s| pazes.get(&s.response_id));

        let input_units = if !st.gain_unit.is_empty() {
            st.gain_unit.clone()
        } else {
            sensor.map(|s| s.unit.clone()).unwrap_or_default()
        };
        if input_units.is_empty() {
            continue;
        }
        let mut stages = Vec::new();
        let dl_gain = dl.map(|d| d.gain).unwrap_or(1.0);
        let mut sens_freq = st.gain_freq.unwrap_or(1.0);

        if let Some(p) = paz {
            let laplace_hz = p.kind == 'B';
            let is_flat_digital = p.kind == 'D' && p.zeros.is_empty() && p.poles.is_empty();
            sens_freq = st.gain_freq.unwrap_or(p.gain_freq);
            stages.push(RespStage {
                sequence: 1,
                input_units: input_units.clone(),
                output_units: if is_flat_digital {
                    "COUNTS".into()
                } else {
                    "V".into()
                },
                filter: Some(RespFilter::Paz(RespPaz {
                    laplace_hz,
                    a0: if p.norm_factor > 0.0 {
                        p.norm_factor
                    } else {
                        1.0
                    },
                    a0_freq: if p.norm_freq > 0.0 {
                        p.norm_freq
                    } else {
                        sens_freq
                    },
                    zeros: p.zeros.clone(),
                    poles: p.poles.clone(),
                })),
                decimation: None,
                gain: Some((p.gain, p.gain_freq)),
            });
            if dl_gain != 1.0 || !is_flat_digital {
                stages.push(RespStage {
                    sequence: 2,
                    input_units: "V".into(),
                    output_units: "COUNTS".into(),
                    filter: None,
                    decimation: None,
                    gain: Some((dl_gain, sens_freq)),
                });
            }
        } else if let Some(g) = st.gain {
            stages.push(RespStage {
                sequence: 1,
                input_units: input_units.clone(),
                output_units: "COUNTS".into(),
                filter: None,
                decimation: None,
                gain: Some((g, sens_freq)),
            });
        } else {
            continue;
        }

        let overall = st.gain.or_else(|| {
            paz.map(|p| p.gain * dl_gain)
                .filter(|v| v.is_finite() && *v != 0.0)
        });
        out.push(RespEpoch {
            net: st.net,
            sta: st.sta,
            loc: st.loc,
            cha: st.cha,
            start: st.start,
            end: st.end,
            stages,
            sensitivity: overall.map(|g| (g, sens_freq)),
            source_file: source_file.to_string(),
            format: "SeisComP XML".to_string(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 3. FDSN StationXML response parser
// ---------------------------------------------------------------------------

/// Parses FDSN StationXML (`<FDSNStationXML>`) channel responses with full
/// multi-stage PAZ / FIR / StageGain / InstrumentSensitivity and epoch dates.
pub fn parse_stationxml_responses(text: &str, source_file: &str) -> Result<Vec<RespEpoch>, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);

    let mut out = Vec::new();
    let mut cur_net = String::new();
    let mut cur_sta = String::new();
    let mut cur_ep: Option<RespEpoch> = None;
    let mut cur_stage: Option<RespStage> = None;
    let mut cur_paz: Option<RespPaz> = None;
    let mut cur_fir: Option<RespFir> = None;
    let mut cur_decim: Option<RespDecimation> = None;
    let mut cur_complex: Option<(bool, f64, f64)> = None; // (is_zero, re, im)
    let mut cur_stage_gain: Option<(f64, f64)> = None;
    let mut cur_sens: Option<(f64, f64)> = None;
    let mut sens_input_unit = String::new();
    let mut path: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "Network" => cur_net = xml_attr(&e, b"code").unwrap_or_default(),
                    "Station" => cur_sta = xml_attr(&e, b"code").unwrap_or_default(),
                    "Channel" => {
                        let cha = xml_attr(&e, b"code").unwrap_or_default();
                        let loc = normalize_loc(&xml_attr(&e, b"locationCode").unwrap_or_default());
                        let start = xml_attr(&e, b"startDate")
                            .and_then(|s| parse_iso_utc(&s))
                            .unwrap_or(0.0);
                        let end = xml_attr(&e, b"endDate").and_then(|s| parse_iso_utc(&s));
                        sens_input_unit.clear();
                        cur_ep = Some(RespEpoch {
                            net: cur_net.clone(),
                            sta: cur_sta.clone(),
                            loc,
                            cha,
                            start,
                            end,
                            stages: Vec::new(),
                            sensitivity: None,
                            source_file: source_file.to_string(),
                            format: "StationXML".to_string(),
                        });
                    }
                    "InstrumentSensitivity" => cur_sens = Some((0.0, 1.0)),
                    "Stage" => {
                        let seq = xml_attr(&e, b"number")
                            .and_then(|s| s.parse::<u32>().ok())
                            .unwrap_or(1);
                        cur_stage = Some(RespStage {
                            sequence: seq,
                            input_units: String::new(),
                            output_units: String::new(),
                            filter: None,
                            decimation: None,
                            gain: None,
                        });
                    }
                    "PolesZeros" => {
                        cur_paz = Some(RespPaz {
                            laplace_hz: false,
                            a0: 1.0,
                            a0_freq: 1.0,
                            zeros: Vec::new(),
                            poles: Vec::new(),
                        });
                    }
                    "FIR" | "Coefficients" => {
                        cur_fir = Some(RespFir {
                            symmetry: FirSymmetry::Asym,
                            coeffs: Vec::new(),
                        });
                    }
                    "Decimation" => {
                        cur_decim = Some(RespDecimation {
                            input_sample_rate: 0.0,
                            factor: 1,
                            offset: 0,
                            estimated_delay: 0.0,
                            correction_applied: 0.0,
                        });
                    }
                    "StageGain" => cur_stage_gain = Some((0.0, 1.0)),
                    "Zero" => cur_complex = Some((true, 0.0, 0.0)),
                    "Pole" => cur_complex = Some((false, 0.0, 0.0)),
                    _ => {}
                }
                path.push(name);
            }
            Ok(Event::Text(t)) => {
                let val = t.decode().unwrap_or_default().trim().to_string();
                if val.is_empty() {
                    buf.clear();
                    continue;
                }
                let tag = path.last().map(String::as_str).unwrap_or("");
                let parent = path
                    .len()
                    .checked_sub(2)
                    .and_then(|i| path.get(i))
                    .map(String::as_str)
                    .unwrap_or("");

                if let Some((_, re, im)) = cur_complex.as_mut() {
                    match tag {
                        "Real" => {
                            if let Ok(v) = val.parse::<f64>() {
                                *re = v;
                            }
                        }
                        "Imaginary" => {
                            if let Ok(v) = val.parse::<f64>() {
                                *im = v;
                            }
                        }
                        _ => {}
                    }
                } else if let Some(p) = cur_paz.as_mut() {
                    match (parent, tag) {
                        (_, "PzTransferFunctionType") => {
                            p.laplace_hz = val.contains("HERTZ");
                        }
                        (_, "NormalizationFactor") => {
                            if let Ok(v) = val.parse::<f64>() {
                                p.a0 = v;
                            }
                        }
                        (_, "NormalizationFrequency") => {
                            if let Ok(v) = val.parse::<f64>() {
                                p.a0_freq = v;
                            }
                        }
                        ("InputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.input_units = val.to_ascii_uppercase();
                            }
                        }
                        ("OutputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.output_units = val.to_ascii_uppercase();
                            }
                        }
                        _ => {}
                    }
                } else if let Some(f) = cur_fir.as_mut() {
                    match (parent, tag) {
                        (_, "Symmetry") => {
                            f.symmetry = match val.as_str() {
                                "ODD" => FirSymmetry::Sym1,
                                "EVEN" => FirSymmetry::Sym2,
                                _ => FirSymmetry::Asym,
                            };
                        }
                        (_, "NumeratorCoefficient") | (_, "Numerator") => {
                            if let Ok(v) = val.parse::<f64>() {
                                f.coeffs.push(v);
                            }
                        }
                        ("InputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.input_units = val.to_ascii_uppercase();
                            }
                        }
                        ("OutputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.output_units = val.to_ascii_uppercase();
                            }
                        }
                        _ => {}
                    }
                } else if let Some(d) = cur_decim.as_mut() {
                    match tag {
                        "InputSampleRate" => {
                            if let Ok(v) = val.parse::<f64>() {
                                d.input_sample_rate = v;
                            }
                        }
                        "Factor" => {
                            if let Ok(v) = val.parse::<u32>() {
                                d.factor = v;
                            }
                        }
                        "Offset" => {
                            if let Ok(v) = val.parse::<i32>() {
                                d.offset = v;
                            }
                        }
                        "Delay" => {
                            if let Ok(v) = val.parse::<f64>() {
                                d.estimated_delay = v;
                            }
                        }
                        "Correction" => {
                            if let Ok(v) = val.parse::<f64>() {
                                d.correction_applied = v;
                            }
                        }
                        _ => {}
                    }
                } else if let Some((g, f)) = cur_stage_gain.as_mut() {
                    match tag {
                        "Value" => {
                            if let Ok(v) = val.parse::<f64>() {
                                *g = v;
                            }
                        }
                        "Frequency" => {
                            if let Ok(v) = val.parse::<f64>() {
                                *f = v;
                            }
                        }
                        _ => {}
                    }
                } else if let Some((g, f)) = cur_sens.as_mut() {
                    match (parent, tag) {
                        ("InstrumentSensitivity", "Value") => {
                            if let Ok(v) = val.parse::<f64>() {
                                *g = v;
                            }
                        }
                        ("InstrumentSensitivity", "Frequency") => {
                            if let Ok(v) = val.parse::<f64>() {
                                *f = v;
                            }
                        }
                        ("InputUnits", "Name") => {
                            sens_input_unit = val.to_ascii_uppercase();
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                match name {
                    "Zero" | "Pole" => {
                        if let (Some((is_zero, re, im)), Some(p)) =
                            (cur_complex.take(), cur_paz.as_mut())
                        {
                            let c = Complex64::new(re, im);
                            if is_zero {
                                p.zeros.push(c);
                            } else {
                                p.poles.push(c);
                            }
                        }
                    }
                    "PolesZeros" => {
                        if let (Some(p), Some(st)) = (cur_paz.take(), cur_stage.as_mut()) {
                            st.filter = Some(RespFilter::Paz(p));
                        }
                    }
                    "FIR" | "Coefficients" => {
                        if let (Some(f), Some(st)) = (cur_fir.take(), cur_stage.as_mut()) {
                            st.filter = Some(RespFilter::Fir(f));
                        }
                    }
                    "Decimation" => {
                        if let (Some(d), Some(st)) = (cur_decim.take(), cur_stage.as_mut()) {
                            st.decimation = Some(d);
                        }
                    }
                    "StageGain" => {
                        if let (Some(gf), Some(st)) = (cur_stage_gain.take(), cur_stage.as_mut()) {
                            st.gain = Some(gf);
                        }
                    }
                    "Stage" => {
                        if let (Some(st), Some(ep)) = (cur_stage.take(), cur_ep.as_mut()) {
                            ep.stages.push(st);
                        }
                    }
                    "InstrumentSensitivity" => {
                        if let (Some((g, f)), Some(ep)) = (cur_sens.take(), cur_ep.as_mut())
                            && g != 0.0
                        {
                            ep.sensitivity = Some((g, f));
                        }
                    }
                    "Channel" => {
                        if let Some(mut ep) = cur_ep.take() {
                            ep.stages.sort_by_key(|s| s.sequence);
                            if ep.stages.is_empty()
                                && let Some((g, f)) = ep.sensitivity
                                && !sens_input_unit.is_empty()
                            {
                                ep.stages.push(RespStage {
                                    sequence: 1,
                                    input_units: sens_input_unit.clone(),
                                    output_units: "COUNTS".into(),
                                    filter: None,
                                    decimation: None,
                                    gain: Some((g, f)),
                                });
                            }
                            if !ep.stages.is_empty() {
                                out.push(ep);
                            }
                        }
                    }
                    _ => {}
                }
                path.pop();
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("StationXML parse error: {err}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_seiscomp_xml_vel_and_acc_streams() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<seiscomp xmlns="http://geofon.gfz-potsdam.de/ns/seiscomp3-schema/0.10" version="0.10">
  <Inventory>
    <sensor publicID="Sensor-VEL" response="PAZ-VEL"><unit>m/s</unit></sensor>
    <sensor publicID="Sensor-ACC" response="PAZ-ACC"><unit>m/s**2</unit></sensor>
    <datalogger publicID="DL-VEL"><gain>858993458.8</gain></datalogger>
    <datalogger publicID="DL-ACC"><gain>1</gain></datalogger>
    <responsePAZ publicID="PAZ-VEL">
      <type>A</type><gain>100</gain><gainFrequency>4.5</gainFrequency>
      <normalizationFactor>171.9985</normalizationFactor><normalizationFrequency>4.5</normalizationFrequency>
      <zeros>(0,0) (0,0)</zeros>
      <poles>(-2.221,2.222) (-2.221,-2.222) (-169.646,0)</poles>
    </responsePAZ>
    <responsePAZ publicID="PAZ-ACC">
      <type>D</type><gain>1670.703</gain><gainFrequency>1</gainFrequency>
      <normalizationFactor>1</normalizationFactor><normalizationFrequency>1</normalizationFrequency>
    </responsePAZ>
    <network code="CN">
      <station code="NMODS">
        <sensorLocation code="00">
          <stream code="EHZ" sensor="Sensor-VEL" datalogger="DL-VEL">
            <start>2020-01-01T00:00:00Z</start>
            <gain>85899345880</gain><gainFrequency>4.5</gainFrequency><gainUnit>m/s</gainUnit>
          </stream>
          <stream code="ENZ" sensor="Sensor-ACC" datalogger="DL-ACC">
            <start>2020-01-01T00:00:00Z</start>
            <end>2025-01-01T00:00:00Z</end>
            <gain>1670.703</gain><gainUnit>m/s**2</gainUnit>
          </stream>
        </sensorLocation>
      </station>
    </network>
  </Inventory>
</seiscomp>"#;
        let eps = parse_seiscomp_xml(xml, "seiscomp_xml.xml").unwrap();
        assert_eq!(eps.len(), 2);
        let ehz = eps.iter().find(|e| e.cha == "EHZ").unwrap();
        assert_eq!(ehz.net, "CN");
        assert_eq!(ehz.sta, "NMODS");
        assert_eq!(ehz.loc, "00");
        assert_eq!(ehz.stages.len(), 2);
        assert!(ehz.contains(1_700_000_000.0));
        assert!(!ehz.contains(1_500_000_000.0));

        let enz = eps.iter().find(|e| e.cha == "ENZ").unwrap();
        assert!(enz.contains(1_700_000_000.0));
        assert!(!enz.contains(1_800_000_000.0));
    }

    #[test]
    fn parses_multi_epoch_seed_resp_and_matches_by_time() {
        let resp = r#"
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2008,358,00:00:00.0000
B052F23     End date:    2012,158,23:59:59.0000
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  1000.0
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           1000.0
B058F05     Frequency of sensitivity:              1.0
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2012,159,00:00:00.0000
B052F23     End date:    No Ending Time
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  2000.0
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           2000.0
B058F05     Frequency of sensitivity:              1.0
"#;
        let eps = parse_seed_resp(resp, "RESP.TW.ALS.10.HHZ").unwrap();
        assert_eq!(eps.len(), 2);
        let t_2010 = parse_iso_utc("2010-06-01T00:00:00Z").unwrap();
        let t_2020 = parse_iso_utc("2020-06-01T00:00:00Z").unwrap();
        let t_2005 = parse_iso_utc("2005-01-01T00:00:00Z").unwrap();
        assert_eq!(
            eps.iter()
                .find(|e| e.contains(t_2010))
                .unwrap()
                .overall_sensitivity(),
            1000.0
        );
        assert_eq!(
            eps.iter()
                .find(|e| e.contains(t_2020))
                .unwrap()
                .overall_sensitivity(),
            2000.0
        );
        assert!(eps.iter().find(|e| e.contains(t_2005)).is_none());
    }

    #[test]
    fn sqlite_store_imports_dedups_overwrites_queries_and_clears() {
        let tmp = std::env::temp_dir().join(format!("qn-resp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let resp_v1 = r#"
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2012,159,00:00:00.0000
B052F23     End date:    No Ending Time
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  1000.0
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           1000.0
B058F05     Frequency of sensitivity:              1.0
"#;
        // Different filename, same (TW, ALS, 10, HHZ, 2012-159) epoch with updated gain 2500.0
        let resp_v2 = resp_v1.replace("1000.0", "2500.0");
        let f1 = tmp.join("RESP.TW.ALS.10.HHZ");
        let f2 = tmp.join("updated_als.resp");
        fs::write(&f1, resp_v1).unwrap();
        fs::write(&f2, resp_v2).unwrap();

        let store = ResponseStore::open_in_memory().unwrap();
        let s1 = store.import_paths(&[f1]).unwrap();
        assert_eq!(s1.epoch_count, 1);
        assert_eq!(s1.channel_count, 1);
        assert_eq!(s1.station_count, 1);
        assert_eq!(s1.last_import.as_ref().unwrap().added, 1);
        assert_eq!(s1.last_import.as_ref().unwrap().replaced, 0);

        let nslc = Nslc::new("TW", "ALS", "10", "HHZ");
        let t_2020 = parse_iso_utc("2020-06-01T00:00:00Z").unwrap();
        match store.lookup(&nslc, t_2020) {
            ResponseLookup::Matched(ep) => assert_eq!(ep.overall_sensitivity(), 1000.0),
            other => panic!("expected Matched, got {other:?}"),
        }

        // Importing f2 overwrites the existing epoch instead of creating a duplicate
        let s2 = store.import_paths(&[f2]).unwrap();
        assert_eq!(s2.epoch_count, 1);
        assert_eq!(s2.last_import.as_ref().unwrap().added, 0);
        assert_eq!(s2.last_import.as_ref().unwrap().replaced, 1);
        match store.lookup(&nslc, t_2020) {
            ResponseLookup::Matched(ep) => {
                assert_eq!(ep.overall_sensitivity(), 2500.0);
                assert_eq!(ep.source_file, "updated_als.resp");
            }
            other => panic!("expected overwritten Matched, got {other:?}"),
        }

        // Out-of-range timestamp reports OutOfRange
        let t_2010 = parse_iso_utc("2010-01-01T00:00:00Z").unwrap();
        assert!(matches!(
            store.lookup(&nslc, t_2010),
            ResponseLookup::OutOfRange(spans) if spans.len() == 1
        ));

        // Search query works across tokens
        let rows = store.query("tw als", 50).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cha, "HHZ");

        // Delete single epoch
        let s3 = store
            .delete_epoch("TW", "ALS", "10", "HHZ", rows[0].start_ms)
            .unwrap();
        assert_eq!(s3.epoch_count, 0);

        // insert_epochs with overwrite = false adds new epochs without overwriting existing ones
        let fdsn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1" schemaVersion="1.2">
  <Network code="IU">
    <Station code="TATO">
      <Channel code="BHZ" locationCode="00" startDate="2015-01-01T00:00:00Z">
        <Response>
          <InstrumentSensitivity>
            <Value>123456.0</Value>
            <Frequency>1.0</Frequency>
            <InputUnits><Name>M/S</Name></InputUnits>
            <OutputUnits><Name>COUNTS</Name></OutputUnits>
          </InstrumentSensitivity>
        </Response>
      </Channel>
    </Station>
  </Network>
</FDSNStationXML>"#;
        let parsed = parse_stationxml_responses(fdsn_xml, "FDSN (test)").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(store.insert_epochs(parsed.clone(), false).unwrap(), 1);
        // Re-inserting same epoch with overwrite=false is ignored (0 rows written)
        let mut modified = parsed;
        modified[0].source_file = "FDSN (other)".into();
        assert_eq!(store.insert_epochs(modified, false).unwrap(), 0);
        let tato = Nslc::new("IU", "TATO", "00", "BHZ");
        match store.lookup(&tato, t_2020) {
            ResponseLookup::Matched(ep) => assert_eq!(ep.source_file, "FDSN (test)"),
            other => panic!("expected FDSN StationXML Matched, got {other:?}"),
        }

        // Clear
        let s4 = store.clear().unwrap();
        assert_eq!(s4.epoch_count, 0);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn smoke_test_real_reference_response_files_if_present() {
        let sc = Path::new("/Users/yuyu1015/Downloads/Telegram Desktop/seiscomp_xml.xml");
        if sc.is_file() {
            let text = fs::read_to_string(sc).unwrap();
            let eps = parse_seiscomp_xml(&text, "seiscomp_xml.xml").unwrap();
            assert_eq!(eps.len(), 6, "expected 6 streams in seiscomp_xml.xml");
            for ep in &eps {
                let h = qn_dsp::eval_response(ep, &[1.0, 4.5], qn_dsp::GroundMotion::Acceleration)
                    .expect("eval_response on seiscomp_xml stream");
                assert!(h[1].norm() > 0.0 && h[1].norm().is_finite());
            }
        }
        for dir in [
            "/Users/yuyu1015/Documents/GitHub/gdms-server/Resp_CWASN",
            "/Users/yuyu1015/Documents/GitHub/gdms-server/Resp_TSMIP",
        ] {
            let p = Path::new(dir);
            if p.is_dir() {
                let mut files: Vec<PathBuf> = fs::read_dir(p)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|f| f.is_file())
                    .collect();
                files.sort();
                assert!(files.len() > 10, "expected files in {dir}");
                for f in files.iter().take(10) {
                    let text = fs::read_to_string(f).unwrap();
                    let name = f.file_name().unwrap().to_string_lossy();
                    let eps = parse_seed_resp(&text, &name).unwrap();
                    assert!(!eps.is_empty(), "empty epochs in {name}");
                    let h = qn_dsp::eval_response(
                        &eps[0],
                        &[1.0, 5.0],
                        qn_dsp::GroundMotion::Acceleration,
                    )
                    .expect("eval_response on real RESP");
                    assert!(h[0].norm() > 0.0 && h[0].norm().is_finite());
                }
            }
        }
    }
}
