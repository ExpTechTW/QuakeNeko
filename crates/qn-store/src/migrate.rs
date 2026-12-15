//! Table-layout migrations, versioned by `PRAGMA user_version`.
//!
//! The steps live in `migrations/NNNN_*.sql` and are compiled in. When a file
//! is older than this build, [`crate::Store::open`] first copies it with
//! `VACUUM INTO '<file>.bak-v<old>'` (keeping one backup), then applies every
//! missing step in one transaction.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, TransactionBehavior};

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

/// Copy the database to [`backup_path`] and delete older backups of it.
pub(crate) fn backup(conn: &Connection, db: &Path, version: u32) -> Result<PathBuf, StoreError> {
    let target = backup_path(db, version);
    // VACUUM INTO refuses an existing target, for example one left by a
    // migration that failed after its backup.
    match fs::remove_file(&target) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(StoreError::io(format!("remove {}", target.display()), e)),
    }
    let target_str = target
        .to_str()
        .ok_or_else(|| StoreError::InvalidPath(target.clone()))?;
    conn.execute("VACUUM INTO ?1", [target_str])?;
    prune_backups(db, &target);
    Ok(target)
}

/// Delete `<db>.bak-v*` except `keep`. A backup that cannot be deleted is
/// harmless, so failures are ignored.
fn prune_backups(db: &Path, keep: &Path) {
    let Some(name) = db.file_name() else { return };
    let prefix = format!("{}.bak-v", name.to_string_lossy());
    let dir = match db.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path != keep && entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = fs::remove_file(&path);
        }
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
