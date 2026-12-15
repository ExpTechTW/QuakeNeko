//! The one-time move of the old response database
//! (`<app_data_dir>/responses.db`) into the store (docs/STATE.md 3.4, P15).
//!
//! **Lossless, including the WAL (D27).** The old file ran in WAL mode, and
//! its newest rows may live only in `responses.db-wal`. The migration copies
//! the file and its `-wal` (and a hot `-journal`, if any) into a staging
//! directory, attaches the copy to the store's writer (SQLite replays the
//! copied WAL, rebuilding the index the `-shm` held), and copies every row
//! with `INSERT … SELECT` in one store transaction, classifying `origin` from
//! the source label. The `-shm` is never copied: it is only an index of the
//! WAL, and a stale one must not be trusted.
//!
//! **Crash-safe.** The originals are never opened, only read by the copy:
//! - before the commit, a crash or an error leaves them untouched, and the
//!   next start begins again (a leftover staging directory is replaced);
//! - the copy commits in one transaction with `meta.migrated.responses.db`;
//! - only after the commit are the originals renamed, the `-wal`, `-shm` and
//!   `-journal` first and the database last, to `responses.db.migrated` and
//!   its matching sidecars. The database is what starts a migration, so a
//!   crash among the renames makes the next start copy it again;
//! - copying again is idempotent: a stored row is replaced only by a strictly
//!   newer `updated_at`, so nothing written since is lost.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use qn_store::StoreError;

use super::RESPONSES_DB_FILENAME;
use super::store::{RESPONSES_TABLE, ResponseStore};

/// What [`migrate_legacy_responses`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegacyMigration {
    /// There is no old file.
    NotFound,
    /// Every row of the old file is in the store, and the old file and its
    /// sidecars were renamed to `renamed` (`responses.db.migrated`, or with
    /// a number when that name was taken).
    Migrated {
        /// Rows in the old file.
        rows: usize,
        /// Of those, imported from files.
        user: usize,
        /// Of those, downloaded (`FDSN (…)` labels).
        fdsn: usize,
        renamed: PathBuf,
    },
}

/// Why the migration did not finish. The old files are left as they were,
/// unless only the renames failed ([`LegacyError::Rename`]): the rows are in
/// the store then, and the next start renames again.
#[derive(Debug, thiserror::Error)]
pub enum LegacyError {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("copy the old responses into the store: {0}")]
    Store(#[from] StoreError),
    #[error("the responses are in the store, but renaming {path} failed: {source}")]
    Rename {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn io_error(context: String) -> impl FnOnce(io::Error) -> LegacyError {
    move |source| LegacyError::Io { context, source }
}

/// `path` with `suffix` added to its file name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = OsString::from(path.as_os_str());
    s.push(suffix);
    PathBuf::from(s)
}

/// The sidecars SQLite keeps beside a database, in the order they move.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// The `meta.migrated.<name>` this migration records.
pub const LEGACY_RESPONSES_META: &str = RESPONSES_DB_FILENAME;

/// The old file to migrate, if any: `<app_data>/responses.db`; else, until
/// a migration has been recorded, `<cache>/responses.db`, where builds
/// before the move to the app data directory kept it. After a migration a
/// cache copy is a leftover of that old move (it copied when it could not
/// rename), and copying it again would bring back epochs deleted since.
pub fn legacy_responses_path(
    responses: &ResponseStore,
    app_data: Option<&Path>,
    cache: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = app_data.map(|d| d.join(RESPONSES_DB_FILENAME))
        && path.is_file()
    {
        return Some(path);
    }
    // A store that cannot say is treated as migrated: no stale copy.
    if !matches!(responses.store().migrated(LEGACY_RESPONSES_META), Ok(None)) {
        return None;
    }
    cache
        .filter(|c| Some(*c) != app_data)
        .map(|c| c.join(RESPONSES_DB_FILENAME))
        .filter(|p| p.is_file())
}

/// Copy every row of the old response database at `legacy` into
/// `responses`' table, then rename the old file with its sidecars (see the
/// module notes). A missing file is [`LegacyMigration::NotFound`]. A store
/// opened read-only (a newer build's file) refuses before anything is
/// copied.
pub fn migrate_legacy_responses(
    responses: &ResponseStore,
    legacy: &Path,
) -> Result<LegacyMigration, LegacyError> {
    if !legacy.is_file() {
        return Ok(LegacyMigration::NotFound);
    }
    let store = responses.store();
    if let Some(newer) = store.report().read_only {
        return Err(StoreError::ReadOnly {
            found: newer.found,
            known: newer.known,
        }
        .into());
    }
    let staging = with_suffix(legacy, ".migrating");
    let copied = copy_to_staging(legacy, &staging)
        .and_then(|copy| copy_rows(responses, &copy).map_err(LegacyError::from));
    // Best effort: a staging directory left behind is replaced next time.
    let _ = fs::remove_dir_all(&staging);
    let (rows, user, fdsn) = copied?;
    let renamed = rename_with_sidecars(legacy)?;
    log::info!(
        "responses: moved {rows} epoch(s) ({user} imported, {fdsn} downloaded) from {} into the \
         settings store; the old file is now {}",
        legacy.display(),
        renamed.display()
    );
    Ok(LegacyMigration::Migrated {
        rows,
        user,
        fdsn,
        renamed,
    })
}

/// A fresh `staging` directory holding a copy of `legacy` with its `-wal`
/// and `-journal`. Returns the copied database's path.
fn copy_to_staging(legacy: &Path, staging: &Path) -> Result<PathBuf, LegacyError> {
    match fs::remove_dir_all(staging) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(format!("remove {}", staging.display()))(e)),
    }
    fs::create_dir_all(staging).map_err(io_error(format!("create {}", staging.display())))?;
    let copy = staging.join(RESPONSES_DB_FILENAME);
    fs::copy(legacy, &copy).map_err(io_error(format!("copy {}", legacy.display())))?;
    for side in ["-wal", "-journal"] {
        let from = with_suffix(legacy, side);
        if from.is_file() {
            fs::copy(&from, with_suffix(&copy, side))
                .map_err(io_error(format!("copy {}", from.display())))?;
        }
    }
    Ok(copy)
}

/// Every column of the old table, in the store's order.
const LEGACY_COLUMNS: &str = "net, sta, loc, cha, start_ms, end_ms, start_s, end_s, format, \
     source_file, stage_count, sensitivity, input_units, epoch_json, updated_at";

/// `origin` from the old file's source label (docs/STATE.md 3.4).
const ORIGIN_OF_LABEL: &str = "CASE WHEN source_file LIKE 'FDSN (%' THEN 'fdsn' ELSE 'user' END";

/// Copy the attached file's rows; returns (rows, user, fdsn) of the file.
fn copy_rows(responses: &ResponseStore, copy: &Path) -> Result<(usize, usize, usize), StoreError> {
    responses.store().write_attached(copy, "legacy", |tx| {
        let has_table: i64 = tx.query_row(
            "SELECT count(*) FROM legacy.sqlite_schema WHERE type = 'table' AND name = ?1",
            [RESPONSES_TABLE],
            |r| r.get(0),
        )?;
        let (mut rows, mut user, mut fdsn) = (0usize, 0usize, 0usize);
        if has_table > 0 {
            let (all, downloaded): (i64, i64) = tx.query_row(
                &format!(
                    "SELECT count(*), coalesce(sum({ORIGIN_OF_LABEL} = 'fdsn'), 0) \
                     FROM legacy.response_epochs"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            rows = usize::try_from(all).unwrap_or(0);
            fdsn = usize::try_from(downloaded).unwrap_or(0);
            user = rows - fdsn.min(rows);
            // `WHERE true` keeps the upsert's ON CONFLICT from being read as
            // a join constraint. A stored row is replaced only by a newer one.
            let changed = tx.execute(
                &format!(
                    "INSERT INTO main.response_epochs ({LEGACY_COLUMNS}, origin) \
                     SELECT {LEGACY_COLUMNS}, {ORIGIN_OF_LABEL} FROM legacy.response_epochs \
                     WHERE true \
                     ON CONFLICT (net, sta, loc, cha, start_ms) DO UPDATE SET \
                        end_ms = excluded.end_ms, start_s = excluded.start_s, \
                        end_s = excluded.end_s, format = excluded.format, \
                        source_file = excluded.source_file, \
                        stage_count = excluded.stage_count, \
                        sensitivity = excluded.sensitivity, \
                        input_units = excluded.input_units, \
                        epoch_json = excluded.epoch_json, \
                        updated_at = excluded.updated_at, origin = excluded.origin \
                     WHERE excluded.updated_at > response_epochs.updated_at"
                ),
                [],
            )?;
            if changed > 0 {
                tx.touch_table(RESPONSES_TABLE);
            }
        }
        tx.mark_migrated(
            LEGACY_RESPONSES_META,
            &format!("{rows} epochs ({user} user, {fdsn} fdsn)"),
        )?;
        Ok((rows, user, fdsn))
    })
}

/// The first of `<db>.migrated`, `<db>.migrated-1`, … that is free, with
/// its sidecar names free too.
fn free_target(legacy: &Path) -> PathBuf {
    let taken =
        |base: &Path| base.exists() || SIDECARS.iter().any(|side| with_suffix(base, side).exists());
    let first = with_suffix(legacy, ".migrated");
    if !taken(&first) {
        return first;
    }
    (1u32..)
        .map(|n| with_suffix(legacy, &format!(".migrated-{n}")))
        .find(|p| !taken(p))
        .unwrap_or(first)
}

/// Rename `legacy` and its sidecars together: the sidecars first, the
/// database last, so `<target>` opens with its own WAL.
fn rename_with_sidecars(legacy: &Path) -> Result<PathBuf, LegacyError> {
    let target = free_target(legacy);
    for side in SIDECARS {
        let from = with_suffix(legacy, side);
        if from.exists() {
            fs::rename(&from, with_suffix(&target, side))
                .map_err(|source| LegacyError::Rename { path: from, source })?;
        }
    }
    fs::rename(legacy, &target).map_err(|source| LegacyError::Rename {
        path: legacy.to_path_buf(),
        source,
    })?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use qn_core::Nslc;
    use qn_store::Store;
    use rusqlite::{Connection, params};

    use super::*;
    use crate::responses::store::{EpochRow, ResponseOrigin, write_row};
    use crate::responses::{ResponseLookup, parse_stationxml_responses};

    /// The old build's schema and pragmas (`init_schema` before P15).
    const OLD_SCHEMA: &str = "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS response_epochs (
             net TEXT NOT NULL, sta TEXT NOT NULL, loc TEXT NOT NULL, cha TEXT NOT NULL,
             start_ms INTEGER NOT NULL, end_ms INTEGER, start_s REAL NOT NULL, end_s REAL,
             format TEXT NOT NULL, source_file TEXT NOT NULL, stage_count INTEGER NOT NULL,
             sensitivity REAL, input_units TEXT NOT NULL, epoch_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (net, sta, loc, cha, start_ms)
         );
         CREATE INDEX IF NOT EXISTS idx_response_epochs_nslc_start
             ON response_epochs (net, sta, loc, cha, start_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_response_epochs_nsc
             ON response_epochs (net, sta, cha);";

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-legacy-responses-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// One synthetic epoch of `sta` (`HHZ`, from 2018), labelled `label`.
    fn row(sta: &str, label: &str, gain: f64) -> EpochRow {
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
        let mut eps = parse_stationxml_responses(&xml, label).unwrap();
        EpochRow::from_epoch(eps.remove(0)).unwrap()
    }

    /// Insert `r` into an old-schema connection (no `origin` column).
    fn insert_old(conn: &Connection, r: &EpochRow, updated_at: i64) {
        conn.execute(
            "INSERT INTO response_epochs VALUES \
             (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                r.net,
                r.sta,
                r.loc,
                r.cha,
                r.start_ms,
                r.end_ms,
                r.start_s,
                r.end_s,
                r.format,
                r.source_file,
                r.stage_count,
                r.sensitivity,
                r.input_units,
                r.epoch_json,
                updated_at
            ],
        )
        .unwrap();
    }

    /// (sta, label) of the synthetic old file: two imported, two downloaded.
    const ROWS: [(&str, &str); 4] = [
        ("ALS", "RESP.TW.ALS..HHZ"),
        ("NACB", "my_inventory/nacb.xml"),
        ("TATO", "FDSN (https://service.iris.edu)"),
        ("YULB", "FDSN (http://127.0.0.1:9)"),
    ];

    /// An old WAL-mode file at `<dir>/responses.db` with [`ROWS`], copied
    /// with its `-wal` and `-shm` while the writer is still open and has
    /// never checkpointed: the rows exist only in the WAL (D27).
    fn old_file_copied_while_open(dir: &Path) -> PathBuf {
        let live_dir = dir.join("live");
        fs::create_dir_all(&live_dir).unwrap();
        let live = live_dir.join(RESPONSES_DB_FILENAME);
        let conn = Connection::open(&live).unwrap();
        conn.execute_batch("PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        conn.execute_batch(OLD_SCHEMA).unwrap();
        for (sta, label) in ROWS {
            insert_old(&conn, &row(sta, label, 1000.0), 1_700_000_000);
        }
        let copy = dir.join(RESPONSES_DB_FILENAME);
        for side in ["", "-wal", "-shm"] {
            fs::copy(with_suffix(&live, side), with_suffix(&copy, side)).unwrap();
        }
        drop(conn);
        copy
    }

    fn file_store(dir: &Path) -> ResponseStore {
        ResponseStore::new(Store::open(dir.join("quakeneko.db")).unwrap())
    }

    fn stored(responses: &ResponseStore) -> Vec<(String, String, String, String)> {
        responses
            .store()
            .read(|c| {
                let mut stmt = c.prepare(
                    "SELECT sta, origin, source_file, epoch_json FROM response_epochs \
                     ORDER BY sta",
                )?;
                let rows =
                    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                Ok::<_, StoreError>(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap()
    }

    fn bytes(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap()
    }

    #[test]
    fn a_wal_file_copied_while_open_moves_every_row_and_then_its_files() {
        let dir = temp_dir("wal");
        let old = old_file_copied_while_open(&dir);
        // The rows are only in the WAL: the database file alone has none.
        assert!(fs::metadata(with_suffix(&old, "-wal")).unwrap().len() > 0);
        let alone = dir.join("alone.db");
        fs::copy(&old, &alone).unwrap();
        let rows_alone: i64 = Connection::open(&alone)
            .unwrap()
            .query_row("SELECT count(*) FROM response_epochs", [], |r| r.get(0))
            .unwrap_or(0);
        assert_eq!(rows_alone, 0, "the fixture must keep its rows in the WAL");

        let responses = file_store(&dir.join("store"));
        let changes = responses.store().subscribe();
        let before = responses.revision().unwrap();
        let done = migrate_legacy_responses(&responses, &old).unwrap();
        let renamed = with_suffix(&old, ".migrated");
        assert_eq!(
            done,
            LegacyMigration::Migrated {
                rows: 4,
                user: 2,
                fdsn: 2,
                renamed: renamed.clone(),
            }
        );

        let got = stored(&responses);
        assert_eq!(got.len(), ROWS.len());
        for ((sta, label), (got_sta, origin, source, json)) in ROWS.iter().zip(&got) {
            assert_eq!(got_sta, sta);
            assert_eq!(source, label);
            let want = if label.starts_with("FDSN (") {
                "fdsn"
            } else {
                "user"
            };
            assert_eq!(origin, want, "{sta}");
            assert_eq!(
                json,
                &row(sta, label, 1000.0).epoch_json,
                "{sta} is lossless"
            );
        }
        let nslc = Nslc::new("TW", "ALS", "", "HHZ");
        assert!(matches!(
            responses.lookup(&nslc, 1_600_000_000.0),
            ResponseLookup::Matched(_)
        ));
        assert!(responses.revision().unwrap() > before);
        let change = changes.try_recv().unwrap();
        assert!(change.tables.iter().any(|t| t == RESPONSES_TABLE));
        assert!(
            responses
                .store()
                .migrated(LEGACY_RESPONSES_META)
                .unwrap()
                .is_some()
        );

        // The file and its sidecars moved together; nothing else is left.
        for side in ["", "-wal", "-shm"] {
            assert!(!with_suffix(&old, side).exists(), "{side} still there");
            assert!(with_suffix(&renamed, side).exists(), "{side} not renamed");
        }
        assert!(!with_suffix(&old, ".migrating").exists());
        // Nothing found the next time.
        assert_eq!(
            migrate_legacy_responses(&responses, &old).unwrap(),
            LegacyMigration::NotFound
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_migration_leaves_the_old_files_untouched() {
        let dir = temp_dir("fail");
        let responses = file_store(&dir.join("store"));
        let before = responses.revision().unwrap();

        // Not a database at all.
        let garbage = dir.join("garbage").join(RESPONSES_DB_FILENAME);
        fs::create_dir_all(garbage.parent().unwrap()).unwrap();
        fs::write(&garbage, b"this is not a sqlite file, not even close .....").unwrap();
        fs::write(with_suffix(&garbage, "-wal"), b"no wal either").unwrap();

        // A database whose table lacks a column the copy needs.
        let odd = dir.join("odd").join(RESPONSES_DB_FILENAME);
        fs::create_dir_all(odd.parent().unwrap()).unwrap();
        let conn = Connection::open(&odd).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE response_epochs (net TEXT, sta TEXT);
             INSERT INTO response_epochs VALUES ('TW', 'ALS');",
        )
        .unwrap();
        drop(conn);

        for old in [&garbage, &odd] {
            let sides: Vec<(PathBuf, Vec<u8>)> = ["", "-wal", "-shm"]
                .iter()
                .map(|s| with_suffix(old, s))
                .filter(|p| p.exists())
                .map(|p| {
                    let b = bytes(&p);
                    (p, b)
                })
                .collect();
            assert!(migrate_legacy_responses(&responses, old).is_err());
            for (path, was) in &sides {
                assert_eq!(&bytes(path), was, "{} changed", path.display());
            }
            assert!(!with_suffix(old, ".migrated").exists());
            assert!(!with_suffix(old, ".migrating").exists());
        }
        assert!(stored(&responses).is_empty());
        assert_eq!(
            responses.store().migrated(LEGACY_RESPONSES_META).unwrap(),
            None
        );
        assert_eq!(responses.revision().unwrap(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rerun_after_a_crash_before_the_rename_keeps_newer_rows() {
        let dir = temp_dir("rerun");
        let old = old_file_copied_while_open(&dir);
        let responses = file_store(&dir.join("store"));
        // The crash: the rows committed, the files were not renamed.
        let staged = copy_to_staging(&old, &with_suffix(&old, ".migrating")).unwrap();
        assert_eq!(copy_rows(&responses, &staged).unwrap(), (4, 2, 2));
        fs::remove_dir_all(with_suffix(&old, ".migrating")).unwrap();
        // Since then the user re-imported ALS with a new gain.
        let newer = row("ALS", "RESP.TW.ALS..HHZ", 2500.0);
        responses
            .store()
            .write(|tx| {
                write_row(tx, &newer, ResponseOrigin::User, true, 1_800_000_000)?;
                Ok::<_, StoreError>(())
            })
            .unwrap();

        let done = migrate_legacy_responses(&responses, &old).unwrap();
        assert!(matches!(done, LegacyMigration::Migrated { rows: 4, .. }));
        let got = stored(&responses);
        assert_eq!(got.len(), 4);
        assert_eq!(got[0].3, newer.epoch_json, "the newer import stays");
        assert!(!old.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_source_is_app_data_then_the_cache_until_migrated() {
        let dir = temp_dir("source");
        let app = dir.join("app");
        let cache = dir.join("cache");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&cache).unwrap();
        let responses = file_store(&dir.join("store"));
        assert_eq!(
            legacy_responses_path(&responses, Some(&app), Some(&cache)),
            None
        );
        let in_cache = cache.join(RESPONSES_DB_FILENAME);
        fs::write(&in_cache, b"x").unwrap();
        assert_eq!(
            legacy_responses_path(&responses, Some(&app), Some(&cache)),
            Some(in_cache.clone())
        );
        assert_eq!(
            legacy_responses_path(&responses, None, Some(&cache)),
            Some(in_cache.clone())
        );
        let in_app = app.join(RESPONSES_DB_FILENAME);
        fs::write(&in_app, b"x").unwrap();
        assert_eq!(
            legacy_responses_path(&responses, Some(&app), Some(&cache)),
            Some(in_app.clone())
        );
        responses
            .store()
            .write(|tx| tx.mark_migrated(LEGACY_RESPONSES_META, "done"))
            .unwrap();
        fs::remove_file(&in_app).unwrap();
        assert_eq!(
            legacy_responses_path(&responses, Some(&app), Some(&cache)),
            None,
            "a cache copy after a migration is stale"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_taken_target_gets_a_number_and_a_missing_file_is_not_found() {
        let dir = temp_dir("target");
        let old = dir.join(RESPONSES_DB_FILENAME);
        let responses = file_store(&dir.join("store"));
        assert_eq!(
            migrate_legacy_responses(&responses, &old).unwrap(),
            LegacyMigration::NotFound
        );
        fs::write(with_suffix(&old, ".migrated"), b"earlier").unwrap();
        fs::write(with_suffix(&old, ".migrated-1-wal"), b"earlier").unwrap();
        assert_eq!(free_target(&old), with_suffix(&old, ".migrated-2"));
        let _ = fs::remove_dir_all(&dir);
    }
}
