//! The store: one SQLite file, one writer, a pool of readers, change notices.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::StoreError;
use crate::migrate::{self, MIGRATIONS, Migration, with_suffix};

/// Read connections in the pool of a file-backed store.
pub const DEFAULT_READERS: usize = 4;
/// How often the watcher checks `PRAGMA data_version` for writes made through
/// another connection or process.
pub const DEFAULT_WATCH_INTERVAL: Duration = Duration::from_secs(2);
/// How long a connection waits for a lock held by another connection.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long [`peek`] waits for a locked file before it gives up.
const PEEK_BUSY_TIMEOUT: Duration = Duration::from_millis(250);

const REVISION_KEY: &str = "revision";
/// Prefix of the `meta` keys that record one-time file migrations.
pub const MIGRATED_PREFIX: &str = "migrated.";

/// How to open a [`Store`]. `Default` is what the app uses.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    /// The table-layout steps, oldest first. Must start with [`MIGRATIONS`];
    /// tests append steps to exercise upgrades.
    pub migrations: &'static [Migration],
    /// Read connections of a file-backed store. With 0, reads go through the
    /// writer connection.
    pub readers: usize,
    /// How often to poll `PRAGMA data_version`. `None` turns the background
    /// watcher off; every write still checks first, and
    /// [`Store::check_external`] can be called by hand.
    pub watch_interval: Option<Duration>,
    /// Written to `meta.created_by` once and to `meta.last_opened_by` on every
    /// writable open. `None` writes neither.
    pub app_version: Option<String>,
}

impl Default for StoreOptions {
    fn default() -> Self {
        StoreOptions {
            migrations: MIGRATIONS,
            readers: DEFAULT_READERS,
            watch_interval: Some(DEFAULT_WATCH_INTERVAL),
            app_version: None,
        }
    }
}

/// Who made a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeOrigin {
    /// A [`Store::write`] on this store.
    Local,
    /// Another connection or process, seen through `PRAGMA data_version`.
    External,
}

/// Sent to every subscriber after a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreChange {
    /// `meta.revision` after the change.
    pub revision: u64,
    /// Sections written, sorted. For an external change: the sections whose
    /// `settings.revision` is newer than the last one this store saw.
    pub sections: Vec<String>,
    /// Tables marked with [`WriteTx::touch_table`], sorted. For an external
    /// change the store cannot tell, so it lists every table other than
    /// `meta` and `settings`.
    pub tables: Vec<String>,
    pub origin: ChangeOrigin,
}

/// The file's `user_version` is newer than this build knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewerDatabase {
    pub found: u32,
    pub known: u32,
}

/// What happened while the store was opened, for problem messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenReport {
    /// `user_version` of the file before any migration (0 for a new file).
    pub found_version: u32,
    /// Set when migrations ran: the version they started from.
    pub migrated_from: Option<u32>,
    /// The `VACUUM INTO` copy taken before migrating a file that held data.
    pub backup: Option<PathBuf>,
    /// Where a corrupt file was moved before a fresh one was created.
    pub corrupt_renamed: Option<PathBuf>,
    /// Set when the file comes from a newer build: the store is read-only.
    pub read_only: Option<NewerDatabase>,
}

/// One row of `settings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredSection {
    pub section: String,
    pub schema: u32,
    pub data: Value,
    pub revision: u64,
    /// Unix milliseconds.
    pub updated_at: i64,
}

/// The settings database. Cheap to clone; every clone shares one writer, one
/// reader pool and one subscriber list.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

struct Inner {
    path: Option<PathBuf>,
    writer: Mutex<Writer>,
    readers: Option<Readers>,
    subscribers: Mutex<Vec<Sender<StoreChange>>>,
    report: OpenReport,
    /// Dropping it (with the last `Store`) stops the watcher thread.
    _stop_watch: Option<Sender<()>>,
}

struct Writer {
    conn: Connection,
    /// `PRAGMA data_version` when it was last checked.
    data_version: i64,
    /// The newest `meta.revision` this store has broadcast or seen.
    known_revision: u64,
}

struct Opened {
    writer: Writer,
    readers: Option<Readers>,
    report: OpenReport,
}

impl Writer {
    /// Wrap a ready connection. Reading the revision touches `meta`, so a
    /// damaged schema shows up here, while the open can still recover.
    fn new(conn: Connection) -> Result<Writer, StoreError> {
        Ok(Writer {
            data_version: read_data_version(&conn)?,
            known_revision: read_revision(&conn)?,
            conn,
        })
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.inner.path)
            .field("report", &self.inner.report)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Open (or create) the database at `path` with the default options.
    ///
    /// - Sets WAL, `synchronous = NORMAL`, foreign keys and a busy timeout.
    /// - Migrates an older file after a `VACUUM INTO` backup.
    /// - A file from a newer build opens read-only ([`OpenReport::read_only`]).
    /// - A corrupt file is renamed to `<file>.corrupt-<unix>` and a fresh one is
    ///   created, once ([`OpenReport::corrupt_renamed`]).
    pub fn open(path: impl AsRef<Path>) -> Result<Store, StoreError> {
        Store::open_with(path, StoreOptions::default())
    }

    /// [`Store::open`] with explicit options.
    pub fn open_with(path: impl AsRef<Path>, opts: StoreOptions) -> Result<Store, StoreError> {
        let path = path.as_ref();
        let latest = migrate::latest_version(opts.migrations)?;
        let opened = match open_file(path, &opts, latest) {
            Ok(opened) => opened,
            Err(e) if e.is_corrupt() => {
                let renamed = quarantine(path)?;
                // Exactly one retry: a second failure is returned as is.
                let mut opened = open_file(path, &opts, latest)?;
                opened.report.corrupt_renamed = Some(renamed);
                opened
            }
            Err(e) => return Err(e),
        };
        assemble(Some(path.to_path_buf()), opened, &opts)
    }

    /// A private database in memory, with the same tables. Reads go through
    /// the writer connection and there is no watcher.
    pub fn in_memory() -> Result<Store, StoreError> {
        Store::in_memory_with(StoreOptions::default())
    }

    /// [`Store::in_memory`] with explicit options (`readers` and
    /// `watch_interval` are ignored).
    pub fn in_memory_with(opts: StoreOptions) -> Result<Store, StoreError> {
        migrate::latest_version(opts.migrations)?;
        let mut conn = Connection::open_in_memory()?;
        configure_writer(&conn)?;
        let found = migrate::apply(&mut conn, opts.migrations)?;
        stamp_app_version(&conn, opts.app_version.as_deref())?;
        let report = OpenReport {
            found_version: found,
            migrated_from: Some(found),
            ..OpenReport::default()
        };
        let opened = Opened {
            writer: Writer::new(conn)?,
            readers: None,
            report,
        };
        assemble(None, opened, &opts)
    }

    /// The file, or `None` in memory.
    pub fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    /// What happened while opening.
    pub fn report(&self) -> &OpenReport {
        &self.inner.report
    }

    /// The file comes from a newer build; [`Store::write`] refuses.
    pub fn is_read_only(&self) -> bool {
        self.inner.report.read_only.is_some()
    }

    /// Run `f` on a read connection from the pool. WAL readers never block the
    /// writer; each statement sees the last commit.
    pub fn read<T, E>(&self, f: impl FnOnce(&Connection) -> Result<T, E>) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        match &self.inner.readers {
            Some(readers) => readers.with(f),
            None => f(&self.inner.lock_writer().conn),
        }
    }

    /// Run `f` in one write transaction.
    ///
    /// If `f` returns `Ok`, `meta.revision` grows by one, the transaction
    /// commits, and a [`StoreChange`] goes to every subscriber. If `f` returns
    /// `Err` (or panics) the transaction rolls back and nothing is sent.
    /// A write from another connection found first is broadcast before `f` runs.
    pub fn write<T, E>(&self, f: impl FnOnce(&mut WriteTx<'_>) -> Result<T, E>) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        self.refuse_read_only()?;
        let mut guard = self.inner.lock_writer();
        self.write_locked(&mut guard, f)
    }

    /// [`Store::write`] with the SQLite file at `path` attached as `alias`,
    /// for a one-time migration from an old file (docs/STATE.md 3.4): `f`
    /// reads `alias.<table>` and writes the store in one transaction.
    ///
    /// The file is attached before the transaction begins and detached after
    /// it ends, whether `f` succeeded or not. SQLite opens it read-write and
    /// replays its WAL, which a file copy or rename alone would lose (D27);
    /// when the last connection closes it SQLite also checkpoints that WAL
    /// into the file. Attach a copy when the original must stay untouched.
    pub fn write_attached<T, E>(
        &self,
        path: &Path,
        alias: &str,
        f: impl FnOnce(&mut WriteTx<'_>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        self.refuse_read_only()?;
        let file = path
            .to_str()
            .ok_or_else(|| StoreError::InvalidPath(path.to_path_buf()))?;
        let alias = quote_ident(alias);
        let mut guard = self.inner.lock_writer();
        guard
            .conn
            .execute(&format!("ATTACH DATABASE ?1 AS {alias}"), [file])
            .map_err(StoreError::from)?;
        let out = self.write_locked(&mut guard, f);
        let detached = guard.conn.execute(&format!("DETACH DATABASE {alias}"), []);
        match (out, detached) {
            (Ok(value), Ok(_)) => Ok(value),
            (Err(e), _) => Err(e),
            // Committed, but the file is still attached: report it, so the
            // caller keeps the old file and tries again (a migration step
            // must be idempotent).
            (Ok(_), Err(e)) => Err(StoreError::from(e).into()),
        }
    }

    /// `meta.migrated.<name>`: set when the one-time migration of the old
    /// file `name` committed (docs/STATE.md 3.4).
    pub fn migrated(&self, name: &str) -> Result<Option<String>, StoreError> {
        self.meta(&migrated_key(name))
    }

    fn refuse_read_only(&self) -> Result<(), StoreError> {
        match self.inner.report.read_only {
            Some(NewerDatabase { found, known }) => Err(StoreError::ReadOnly { found, known }),
            None => Ok(()),
        }
    }

    /// One write transaction on the locked writer; see [`Store::write`].
    fn write_locked<T, E>(
        &self,
        guard: &mut MutexGuard<'_, Writer>,
        f: impl FnOnce(&mut WriteTx<'_>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        let Writer {
            conn,
            data_version,
            known_revision,
        } = &mut **guard;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        // Under the write lock no other connection can commit, so this sees
        // every earlier external write.
        if let Some(change) = external_change(&tx, data_version, known_revision)? {
            self.inner.broadcast(&change);
        }
        let base = read_revision(&tx)?;
        let mut wtx = WriteTx {
            tx,
            revision: base + 1,
            sections: BTreeSet::new(),
            tables: BTreeSet::new(),
        };
        let out = f(&mut wtx)?;
        let WriteTx {
            tx,
            revision,
            sections,
            tables,
        } = wtx;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![REVISION_KEY, revision.to_string()],
        )
        .map_err(StoreError::from)?;
        tx.commit().map_err(StoreError::from)?;
        *known_revision = revision;
        self.inner.broadcast(&StoreChange {
            revision,
            sections: sections.into_iter().collect(),
            tables: tables.into_iter().collect(),
            origin: ChangeOrigin::Local,
        });
        Ok(out)
    }

    /// A channel that receives every [`StoreChange`] from now on.
    pub fn subscribe(&self) -> Receiver<StoreChange> {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.inner.lock_subscribers().push(tx);
        rx
    }

    /// Check `PRAGMA data_version` now. When another connection or process
    /// committed since the last check, broadcast and return the change. The
    /// watcher calls this every [`StoreOptions::watch_interval`].
    pub fn check_external(&self) -> Result<Option<StoreChange>, StoreError> {
        self.inner.check_external()
    }

    /// `meta.revision`: 0 for a new store, then one more per write.
    pub fn revision(&self) -> Result<u64, StoreError> {
        self.read(read_revision)
    }

    /// One row of `settings`.
    pub fn section(&self, name: &str) -> Result<Option<StoredSection>, StoreError> {
        self.read(|conn| read_section(conn, name))
    }

    /// One value of `meta`.
    pub fn meta(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.read(|conn| read_meta(conn, key))
    }

    /// Empty every `cache_*` table in one write. Returns the tables emptied.
    pub fn clear_caches(&self) -> Result<Vec<String>, StoreError> {
        self.write(|tx| {
            let tables = table_names(tx, "name LIKE 'cache\\_%' ESCAPE '\\'")?;
            for table in &tables {
                tx.execute(&format!("DELETE FROM {}", quote_ident(table)), [])?;
                tx.touch_table(table);
            }
            Ok(tables)
        })
    }
}

/// The transaction handed to [`Store::write`]. Derefs to the connection, so
/// any SQL can run on it; the helpers below also record what changed for the
/// [`StoreChange`].
pub struct WriteTx<'a> {
    tx: Transaction<'a>,
    revision: u64,
    sections: BTreeSet<String>,
    tables: BTreeSet<String>,
}

impl Deref for WriteTx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.tx
    }
}

impl WriteTx<'_> {
    /// The revision this write commits as.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// List `name` in this write's [`StoreChange::sections`].
    pub fn touch_section(&mut self, name: &str) {
        self.sections.insert(name.to_owned());
    }

    /// List `name` in this write's [`StoreChange::tables`].
    pub fn touch_table(&mut self, name: &str) {
        self.tables.insert(name.to_owned());
    }

    /// One row of `settings`, as this transaction sees it.
    pub fn section(&self, name: &str) -> Result<Option<StoredSection>, StoreError> {
        read_section(self, name)
    }

    /// Insert or replace one section document, stamped with this write's
    /// revision. `data` must be a JSON object.
    pub fn put_section(&mut self, name: &str, schema: u32, data: &Value) -> Result<(), StoreError> {
        if !data.is_object() {
            return Err(StoreError::NotAnObject {
                section: name.to_owned(),
            });
        }
        let text = serde_json::to_string(data)?;
        self.tx.execute(
            "INSERT INTO settings (section, schema, data, revision, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (section) DO UPDATE SET
                 schema = excluded.schema, data = excluded.data,
                 revision = excluded.revision, updated_at = excluded.updated_at",
            params![name, schema, text, to_sql_int(self.revision), now_ms()],
        )?;
        self.touch_section(name);
        Ok(())
    }

    /// Delete one section document. Returns whether it existed.
    pub fn delete_section(&mut self, name: &str) -> Result<bool, StoreError> {
        let n = self
            .tx
            .execute("DELETE FROM settings WHERE section = ?1", [name])?;
        if n > 0 {
            self.touch_section(name);
        }
        Ok(n > 0)
    }

    /// Record that the one-time migration of the old file `name` committed
    /// with this write: `meta.migrated.<name> = value`.
    pub fn mark_migrated(&mut self, name: &str, value: &str) -> Result<(), StoreError> {
        self.set_meta(&migrated_key(name), value)
    }

    /// Set one `meta` value. `revision` is refused: the store owns it.
    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<(), StoreError> {
        if key == REVISION_KEY {
            return Err(StoreError::ReservedMetaKey(key.to_owned()));
        }
        self.tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

/// Read one section without opening a store: read-only, no migrations, no
/// pragmas. For the shell before the app exists. A missing, locked or
/// unreadable file, or a missing section, gives `None`.
pub fn peek(path: impl AsRef<Path>, section: &str) -> Option<Value> {
    let path = path.as_ref();
    if !path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.busy_timeout(PEEK_BUSY_TIMEOUT).ok()?;
    let text: String = conn
        .query_row(
            "SELECT data FROM settings WHERE section = ?1",
            [section],
            |r| r.get(0),
        )
        .optional()
        .ok()??;
    serde_json::from_str(&text).ok()
}

/// The `meta` key of a finished one-time migration of the old file `name`.
pub fn migrated_key(name: &str) -> String {
    format!("{MIGRATED_PREFIX}{name}")
}

/// `meta.revision` on any connection to the store.
pub fn read_revision(conn: &Connection) -> Result<u64, StoreError> {
    // Only this crate writes the value; anything unparsable counts as 0.
    Ok(read_meta(conn, REVISION_KEY)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0))
}

/// One `meta` value on any connection to the store.
pub fn read_meta(conn: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// One `settings` row on any connection to the store.
pub fn read_section(conn: &Connection, name: &str) -> Result<Option<StoredSection>, StoreError> {
    let row = conn
        .query_row(
            "SELECT schema, data, revision, updated_at FROM settings WHERE section = ?1",
            [name],
            |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((schema, text, revision, updated_at)) = row else {
        return Ok(None);
    };
    Ok(Some(StoredSection {
        section: name.to_owned(),
        schema,
        data: serde_json::from_str(&text)?,
        revision: u64::try_from(revision).unwrap_or(0),
        updated_at,
    }))
}

impl Inner {
    fn lock_writer(&self) -> MutexGuard<'_, Writer> {
        // A panic inside a write rolls its transaction back while unwinding,
        // so the connection behind a poisoned lock is still consistent.
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_subscribers(&self) -> MutexGuard<'_, Vec<Sender<StoreChange>>> {
        self.subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn broadcast(&self, change: &StoreChange) {
        self.lock_subscribers()
            .retain(|tx| tx.send(change.clone()).is_ok());
    }

    fn check_external(&self) -> Result<Option<StoreChange>, StoreError> {
        let mut guard = self.lock_writer();
        let Writer {
            conn,
            data_version,
            known_revision,
        } = &mut *guard;
        let change = external_change(conn, data_version, known_revision)?;
        if let Some(change) = &change {
            self.broadcast(change);
        }
        Ok(change)
    }
}

/// Compare `PRAGMA data_version` with the last value seen; on a change, work
/// out which sections moved past `known_revision`.
fn external_change(
    conn: &Connection,
    data_version: &mut i64,
    known_revision: &mut u64,
) -> Result<Option<StoreChange>, StoreError> {
    let now = read_data_version(conn)?;
    if now == *data_version {
        return Ok(None);
    }
    *data_version = now;
    let revision = read_revision(conn)?;
    let mut stmt =
        conn.prepare("SELECT section FROM settings WHERE revision > ?1 ORDER BY section")?;
    let sections = stmt
        .query_map([to_sql_int(*known_revision)], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let tables = table_names(conn, "name NOT IN ('meta', 'settings')")?;
    *known_revision = (*known_revision).max(revision);
    Ok(Some(StoreChange {
        revision,
        sections,
        tables,
        origin: ChangeOrigin::External,
    }))
}

fn read_data_version(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

/// User tables matching `filter` (an SQL condition on `name`), sorted.
fn table_names(conn: &Connection, filter: &str) -> Result<Vec<String>, StoreError> {
    let sql = format!(
        "SELECT name FROM sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND {filter}
         ORDER BY name"
    );
    let mut stmt = conn.prepare(&sql)?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn to_sql_int(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn configure_writer(conn: &Connection) -> Result<(), StoreError> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // A file switches to WAL; an in-memory database reports "memory".
    let _mode: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(())
}

fn open_reader(path: &Path) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(conn)
}

fn stamp_app_version(conn: &Connection, app_version: Option<&str>) -> Result<(), StoreError> {
    let Some(version) = app_version else {
        return Ok(());
    };
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES ('created_by', ?1)",
        [version],
    )?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('last_opened_by', ?1)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [version],
    )?;
    Ok(())
}

fn open_file(path: &Path, opts: &StoreOptions, latest: u32) -> Result<Opened, StoreError> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)
            .map_err(|e| StoreError::io(format!("create {}", dir.display()), e))?;
    }
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // The first read of the header: a file that is not a database fails here.
    let found = migrate::user_version(&conn)?;
    let mut report = OpenReport {
        found_version: found,
        ..OpenReport::default()
    };
    if found > latest {
        // Never write to a newer build's file, not even a pragma.
        drop(conn);
        let conn = open_reader(path)?;
        conn.pragma_update(None, "query_only", true)?;
        report.read_only = Some(NewerDatabase {
            found,
            known: latest,
        });
        let writer = Writer::new(conn)?;
        let readers = Readers::open(path, opts.readers)?;
        return Ok(Opened {
            writer,
            readers,
            report,
        });
    }
    configure_writer(&conn)?;
    if found < latest {
        if migrate::has_schema(&conn)? {
            report.backup = Some(migrate::backup(&conn, path, found)?);
        }
        migrate::apply(&mut conn, opts.migrations)?;
        report.migrated_from = Some(found);
    }
    stamp_app_version(&conn, opts.app_version.as_deref())?;
    let writer = Writer::new(conn)?;
    let readers = Readers::open(path, opts.readers)?;
    Ok(Opened {
        writer,
        readers,
        report,
    })
}

fn assemble(
    path: Option<PathBuf>,
    opened: Opened,
    opts: &StoreOptions,
) -> Result<Store, StoreError> {
    let Opened {
        writer,
        readers,
        report,
    } = opened;
    let watch_every = opts.watch_interval.filter(|_| path.is_some());
    let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(0);
    let inner = Arc::new(Inner {
        path,
        writer: Mutex::new(writer),
        readers,
        subscribers: Mutex::new(Vec::new()),
        report,
        _stop_watch: watch_every.map(|_| stop_tx),
    });
    if let Some(every) = watch_every {
        let weak = Arc::downgrade(&inner);
        thread::Builder::new()
            .name("qn-store-watch".to_owned())
            .spawn(move || watch(weak, stop_rx, every))
            .map_err(|e| StoreError::io("start the store watcher", e))?;
    }
    Ok(Store { inner })
}

/// Poll `data_version` until the store is dropped.
fn watch(inner: Weak<Inner>, stop: Receiver<()>, every: Duration) {
    loop {
        match stop.recv_timeout(every) {
            Err(RecvTimeoutError::Timeout) => {}
            // Disconnected: the last `Store` is gone.
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(inner) = inner.upgrade() else {
            return;
        };
        // A failed poll (for example a file busy past the timeout) is retried
        // at the next tick.
        let _ = inner.check_external();
    }
}

/// Move a corrupt file and its sidecars to `<file>.corrupt-<unix>[-n]`.
fn quarantine(path: &Path) -> Result<PathBuf, StoreError> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut target = with_suffix(path, &format!(".corrupt-{secs}"));
    let mut n = 1;
    while target.exists() {
        target = with_suffix(path, &format!(".corrupt-{secs}-{n}"));
        n += 1;
    }
    fs::rename(path, &target).map_err(|e| {
        StoreError::io(
            format!("rename {} to {}", path.display(), target.display()),
            e,
        )
    })?;
    // A WAL left by the damaged file must not be replayed into the new one.
    for side in ["-wal", "-shm", "-journal"] {
        let from = with_suffix(path, side);
        if from.exists() {
            let to = with_suffix(&target, side);
            fs::rename(&from, &to)
                .map_err(|e| StoreError::io(format!("rename {}", from.display()), e))?;
        }
    }
    Ok(target)
}

/// A fixed set of read-only connections.
struct Readers {
    conns: Vec<Mutex<Connection>>,
    next: AtomicUsize,
}

impl Readers {
    fn open(path: &Path, count: usize) -> Result<Option<Readers>, StoreError> {
        if count == 0 {
            return Ok(None);
        }
        let conns = (0..count)
            .map(|_| open_reader(path).map(Mutex::new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(Readers {
            conns,
            next: AtomicUsize::new(0),
        }))
    }

    /// Run `f` on the first idle connection, starting from a rotating index;
    /// when all are busy, wait for the one at that index.
    fn with<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        let n = self.conns.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed) % n;
        for i in 0..n {
            match self.conns[(start + i) % n].try_lock() {
                Ok(conn) => return f(&conn),
                Err(TryLockError::Poisoned(p)) => return f(&p.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
        }
        let conn = self.conns[start]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        f(&conn)
    }
}
