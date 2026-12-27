//! Table-layout migrations, versioned by `PRAGMA user_version`.
//!
//! The steps live in `migrations/NNNN_*.sql` and are compiled in. When a file
//! is older than this build, [`crate::Store::open`] first takes a verified
//! `VACUUM INTO` backup of it (atomically replacing any earlier backup of
//! the same version), then applies every missing step in one transaction.
//! Older backups are pruned only after the migration succeeds.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::error::StoreError;

/// One step of the table layout. Step `n` takes `user_version` from `n - 1` to `n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: u32,
    /// The file stem, for messages.
    pub name: &'static str,
    pub sql: &'static str,
}

/// The table layout of this build, oldest step first.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_init",
        sql: include_str!("../migrations/0001_init.sql"),
    },
    Migration {
        version: 2,
        name: "0002_responses",
        sql: include_str!("../migrations/0002_responses.sql"),
    },
];

/// The newest `user_version` of `migrations`, after checking that the steps
/// are numbered `1, 2, 3, …`.
pub fn latest_version(migrations: &[Migration]) -> Result<u32, StoreError> {
    for (m, want) in migrations.iter().zip(1u32..) {
        if m.version != want {
            return Err(StoreError::BadMigrations(format!(
                "{} has version {}, expected {want}",
                m.name, m.version
            )));
        }
    }
    migrations
        .last()
        .map(|m| m.version)
        .ok_or_else(|| StoreError::BadMigrations("no migrations".to_owned()))
}

/// `PRAGMA user_version` of the main database.
pub fn user_version(conn: &Connection) -> Result<u32, StoreError> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // The header field is a signed 32-bit integer. A negative value cannot come
    // from this crate, so treat it as newer than anything this build knows.
    Ok(u32::try_from(v).unwrap_or(u32::MAX))
}

/// Where the backup taken before migrating from `version` goes.
pub fn backup_path(db: &Path, version: u32) -> PathBuf {
    with_suffix(db, &format!(".bak-v{version}"))
}

/// `path` with `suffix` appended to its file name.
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = OsString::from(path.as_os_str());
    s.push(suffix);
    PathBuf::from(s)
}

/// Whether the file already holds any table, index or view.
pub(crate) fn has_schema(conn: &Connection) -> Result<bool, StoreError> {
    let n: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    Ok(n > 0)
}

/// Bounded attempts to install a verified backup by renaming it over the
/// target.
const INSTALL_ATTEMPTS: usize = 5;
/// Delay between install attempts.
const INSTALL_RETRY_DELAY: Duration = Duration::from_millis(200);

/// Copy the database to [`backup_path`], atomically.
///
/// The copy is made with `VACUUM INTO` into a fresh, uniquely-named file in
/// the same directory as `db`, verified (integrity, `user_version` and
/// schema), and only then installed by deleting any existing backup of the
/// same version and renaming the verified copy over it. A failed or
/// unverifiable copy is deleted and reported; the pre-existing backup, if
/// any, is left untouched and no migration may follow. This is what keeps a
/// corrupt or stale backup from being reused as a migration safety net.
pub(crate) fn backup(conn: &Connection, db: &Path, version: u32) -> Result<PathBuf, StoreError> {
    // Force WAL contents into the main file so the snapshot is complete.
    // wal_checkpoint returns a row, so consume it with query_row.
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .map_err(|source| StoreError::Sqlite(source))?;
    let target = backup_path(db, version);
    let tmp = unique_tmp_path(db, version);
    let tmp_str = tmp
        .to_str()
        .ok_or_else(|| StoreError::InvalidPath(tmp.clone()))?;
    if let Err(e) = conn.execute("VACUUM INTO ?1", [tmp_str]) {
        // Discard the partial copy; the existing backup stays as it was.
        let _ = fs::remove_file(&tmp);
        return Err(StoreError::Sqlite(e));
    }
    if let Err(e) = validate_backup(&tmp, version) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Verified: install it. `fs::rename` replaces an existing destination
    // on Windows (MoveFileExW) and Unix, so no deletion is needed first;
    // the verified copy is never exposed in the open.
    if let Err(e) = fs::rename(&tmp, &target) {
        // Discard the unverified-by-install copy so no tmp residue remains.
        let _ = fs::remove_file(&tmp);
        return Err(StoreError::io(
            format!("rename {} to {}", tmp.display(), target.display()),
            e,
        ));
    }
    Ok(target)
}

/// A fresh path in `db`'s directory for a backup in progress. Never an
/// existing path and never the backup target.
fn unique_tmp_path(db: &Path, version: u32) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = with_suffix(
            db,
            &format!(".bak-v{version}.tmp-{}-{n}-{nanos}", std::process::id()),
        );
        if !candidate.exists() {
            return candidate;
        }
    }
}

/// Verify a backup file: it must be a readable database that passes
/// `PRAGMA integrity_check`, carries `user_version == version`, and holds
/// schema. Any other outcome is a validation failure.
pub(crate) fn validate_backup(path: &Path, version: u32) -> Result<(), StoreError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| {
        StoreError::Backup(format!(
            "backup at {} is not a readable database",
            path.display()
        ))
    })?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|_| {
            StoreError::Backup(format!(
                "backup at {} fails integrity_check",
                path.display()
            ))
        })?;
    if integrity != "ok" {
        return Err(StoreError::Backup(format!(
            "backup at {} fails integrity_check: {integrity}",
            path.display()
        )));
    }
    if user_version(&conn).map_or(true, |found| found != version) {
        return Err(StoreError::Backup(format!(
            "backup at {} does not carry user_version {version}",
            path.display()
        )));
    }
    if has_schema(&conn).map_or(true, |holds| !holds) {
        return Err(StoreError::Backup(format!(
            "backup at {} holds no schema",
            path.display()
        )));
    }
    Ok(())
}

/// Delete `<db>.bak-v*` except `keep` (when given). Called only after a
/// migration has succeeded. Failures are reported, not swallowed: every
/// offending file is attempted, and the first error is returned.
pub(crate) fn prune_backups(db: &Path, keep: Option<&Path>) -> Result<(), StoreError> {
    let Some(name) = db.file_name() else {
        return Ok(());
    };
    let prefix = format!("{}.bak-v", name.to_string_lossy());
    let dir = match db.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let entries =
        fs::read_dir(dir).map_err(|e| StoreError::io(format!("list {}", dir.display()), e))?;
    let mut first_error: Option<io::Error> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if matches!(keep, Some(k) if k == path) || path == db {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            // Includes leftover `.tmp-` copies of unfinished backups; a
            // successful migration means none of these is needed.
            if let Err(e) = fs::remove_file(&path) {
                if e.kind() != io::ErrorKind::NotFound && first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }
    match first_error {
        Some(e) => Err(StoreError::io("prune backup", e)),
        None => Ok(()),
    }
}

/// Apply every step newer than the file's `user_version`, in one transaction.
/// Returns the version the file had inside that transaction.
pub(crate) fn apply(conn: &mut Connection, migrations: &[Migration]) -> Result<u32, StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read again under the write lock: another process may have migrated the
    // file since it was opened.
    let from = user_version(&tx)?;
    let mut version = from;
    for m in migrations.iter().filter(|m| m.version > from) {
        tx.execute_batch(m.sql)
            .map_err(|source| StoreError::Migration {
                version: m.version,
                source,
            })?;
        version = m.version;
    }
    if version != from {
        tx.pragma_update(None, "user_version", version)?;
    }
    tx.commit()?;
    Ok(from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-store-migrate-test-{tag}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    /// A database file with one table and `user_version == version`.
    fn make_db(path: &Path, version: u32) -> Connection {
        let conn = Connection::open(path).expect("open test db");
        conn.execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (42);")
            .expect("seed schema");
        conn.pragma_update(None, "user_version", version)
            .expect("set user_version");
        conn
    }

    #[test]
    fn validate_backup_accepts_legit_and_rejects_version_mismatch() {
        let dir = temp_dir("validate-legit");
        let path = dir.join("quakeneko.db");
        let conn = make_db(&path, 1);
        drop(conn);
        assert!(validate_backup(&path, 1).is_ok());
        assert!(matches!(
            validate_backup(&path, 2),
            Err(StoreError::Backup(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_backup_rejects_truncated_and_schema_less() {
        let dir = temp_dir("validate-bad");
        let path = dir.join("quakeneko.db");
        {
            let _conn = make_db(&path, 1);
        }
        // Truncate the file: integrity / readability must fail.
        let mut bytes = fs::read(&path).expect("read db");
        bytes.truncate(bytes.len() / 2);
        fs::write(&path, &bytes).expect("truncate db");
        assert!(matches!(
            validate_backup(&path, 1),
            Err(StoreError::Backup(_))
        ));
        // A readable database with no schema.
        let empty = dir.join("empty.db");
        let conn = Connection::open(&empty).expect("open empty db");
        conn.pragma_update(None, "user_version", 1)
            .expect("set user_version");
        drop(conn);
        assert!(matches!(
            validate_backup(&empty, 1),
            Err(StoreError::Backup(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_replaces_a_corrupt_existing_backup_with_a_fresh_valid_one() {
        let dir = temp_dir("backup-replace");
        let path = dir.join("quakeneko.db");
        let conn = make_db(&path, 1);
        let target = backup_path(&path, 1);
        fs::write(&target, b"not a database").expect("plant corrupt backup");
        let out = backup(&conn, &path, 1).expect("backup");
        assert_eq!(out, target);
        // The installed backup is now a valid copy at the old version.
        assert!(validate_backup(&target, 1).is_ok());
        drop(conn);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_backups_keeps_only_the_named_backup() {
        let dir = temp_dir("prune");
        let db = dir.join("quakeneko.db");
        let keep = backup_path(&db, 2);
        for v in [1u32, 3] {
            fs::write(backup_path(&db, v), b"x").expect("plant backup");
        }
        fs::write(with_suffix(&db, ".bak-v2.tmp-1-2-3"), b"x").expect("plant tmp");
        fs::write(&keep, b"x").expect("plant keep");
        assert!(prune_backups(&db, Some(&keep)).is_ok());
        // Prune must have removed everything except `keep`.
        assert!(!backup_path(&db, 1).exists());
        assert!(!backup_path(&db, 3).exists());
        assert!(!with_suffix(&db, ".bak-v2.tmp-1-2-3").exists());
        assert!(keep.exists());
        // With no keep, the remaining backup is pruned too.
        assert!(prune_backups(&db, None).is_ok());
        assert!(!keep.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
