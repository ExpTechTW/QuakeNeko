//! qn-store behaviour: opening, migrations, failure modes, writes, change
//! notices, section codecs and keyed merges. Every file lives in a fresh
//! temporary directory.

use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qn_store::{
    ChangeOrigin, ExportOptions, Fallback, ImportCounts, ImportMode, JsonDocument, JsonSection,
    MIGRATIONS, Merged, Migration, NewerDatabase, Problem, ProblemCode, SectionCodec, SectionDiff,
    SectionError, Store, StoreChange, StoreError, StoreOptions, diff_by_key, diff_maps, field_diff,
    merge_by_key, merge_maps, peek,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// ---------------------------------------------------------------- helpers

/// A unique directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-store-test-{tag}-{}-{n}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("quakeneko.db")
    }

    fn files_containing(&self, needle: &str) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = fs::read_dir(&self.0)
            .expect("read temp dir")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(needle))
            .map(|e| e.path())
            .collect();
        out.sort();
        out
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn no_watcher() -> StoreOptions {
    StoreOptions {
        watch_interval: None,
        ..StoreOptions::default()
    }
}

fn put(store: &Store, section: &str, data: Value) -> u64 {
    store
        .write(|tx| {
            tx.put_section(section, 1, &data)?;
            Ok::<_, StoreError>(tx.revision())
        })
        .expect("write")
}

fn raw(db: &Path) -> Connection {
    let conn = Connection::open(db).expect("open raw connection");
    conn.busy_timeout(Duration::from_secs(5)).expect("busy");
    conn
}

fn raw_user_version(db: &Path) -> i64 {
    raw(db)
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("user_version")
}

/// A typed section with a schema step (1 → 2 renames `step` to `step_s`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Monitor {
    step_s: u32,
    auto: bool,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor {
            step_s: 30,
            auto: true,
        }
    }
}

impl JsonDocument for Monitor {
    const NAME: &'static str = "monitor";
    const SCHEMA: u32 = 2;

    fn migrate(from: u32, mut data: Value) -> Result<Value, SectionError> {
        if from != 1 {
            return Err(SectionError::NoMigration { from, to: 2 });
        }
        if let Some(obj) = data.as_object_mut()
            && let Some(step) = obj.remove("step")
        {
            obj.insert("step_s".to_owned(), step);
        }
        Ok(data)
    }

    fn check(&self) -> Result<(), Vec<Problem>> {
        if (1..=3600).contains(&self.step_s) {
            Ok(())
        } else {
            Err(vec![
                Problem::new(ProblemCode::InvalidValue, "must be between 1 and 3600").at("step_s"),
            ])
        }
    }

    fn summary(&self) -> String {
        format!("step {} s", self.step_s)
    }
}

const MONITOR: JsonSection<Monitor> = JsonSection::new();

/// A keyed map section with a merge rule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    channels: BTreeMap<String, u32>,
}

impl JsonDocument for Prefs {
    const NAME: &'static str = "channel_prefs";
    const SCHEMA: u32 = 1;
    const MODES: &'static [ImportMode] =
        &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let m = merge_maps(local.channels, incoming.channels);
        Merged {
            value: Prefs { channels: m.value },
            counts: m.counts,
        }
    }

    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        SectionDiff::Keyed(diff_maps(&local.channels, &incoming.channels))
    }
}

const PREFS: JsonSection<Prefs> = JsonSection::new();

#[derive(Debug)]
enum TestError {
    Store(StoreError),
    Abort,
}

impl From<StoreError> for TestError {
    fn from(e: StoreError) -> Self {
        TestError::Store(e)
    }
}

// ---------------------------------------------------------------- opening

#[test]
fn reopening_keeps_the_data() {
    let dir = TempDir::new("reopen");
    {
        let store = Store::open(dir.db()).expect("open");
        put(&store, "monitor", json!({"step_s": 10}));
        store
            .write(|tx| tx.set_meta("legacy_imported.monitor", "1"))
            .expect("meta");
    }
    let store = Store::open(dir.db()).expect("reopen");
    assert_eq!(store.path(), Some(dir.db().as_path()));
    let row = store.section("monitor").expect("read").expect("row");
    assert_eq!(row.data, json!({"step_s": 10}));
    assert_eq!(row.schema, 1);
    assert_eq!(row.revision, 1);
    assert!(row.updated_at > 0);
    assert_eq!(store.revision().expect("revision"), 2);
    assert_eq!(
        store.meta("legacy_imported.monitor").expect("meta"),
        Some("1".to_owned())
    );
    assert_eq!(store.report().found_version, latest());
    assert_eq!(store.report().migrated_from, None);
}

#[test]
fn open_creates_missing_parent_directories() {
    let dir = TempDir::new("parents");
    let db = dir.0.join("a").join("b").join("quakeneko.db");
    let store = Store::open(&db).expect("open");
    assert!(db.is_file());
    assert_eq!(store.report().migrated_from, Some(0));
    assert_eq!(store.report().backup, None);
}

#[test]
fn journal_mode_is_wal() {
    let dir = TempDir::new("wal");
    let store = Store::open(dir.db()).expect("open");
    let mode_reader: String = store
        .read(|c| Ok::<_, StoreError>(c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?))
        .expect("reader");
    assert_eq!(mode_reader, "wal");
    let (mode_writer, sync, fk): (String, i64, i64) = store
        .write(|tx| {
            Ok::<_, StoreError>((
                tx.query_row("PRAGMA journal_mode", [], |r| r.get(0))?,
                tx.query_row("PRAGMA synchronous", [], |r| r.get(0))?,
                tx.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?,
            ))
        })
        .expect("writer");
    assert_eq!(mode_writer, "wal");
    assert_eq!(sync, 1, "synchronous = NORMAL");
    assert_eq!(fk, 1);
    // The reader pool connections are read-only.
    let err = store
        .read(|c| Ok::<_, StoreError>(c.execute("DELETE FROM meta", [])?))
        .expect_err("readers refuse writes");
    assert!(matches!(err, StoreError::Sqlite(_)));
}

#[test]
fn in_memory_store_has_the_tables_and_no_file() {
    let store = Store::in_memory().expect("memory");
    assert_eq!(store.path(), None);
    assert!(!store.is_read_only());
    assert_eq!(store.report().migrated_from, Some(0));
    put(&store, "general", json!({"locale": "zh-TW"}));
    let tables: Vec<String> = store
        .read(|c| {
            let mut stmt =
                c.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")?;
            let names = stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Ok::<_, StoreError>(names)
        })
        .expect("tables");
    assert_eq!(
        tables,
        [
            "cache_seedlink_streams",
            "meta",
            "response_epochs",
            "settings"
        ]
    );
    assert_eq!(
        store.section("general").expect("read").expect("row").data,
        json!({"locale": "zh-TW"})
    );
}

#[test]
fn app_version_is_stamped_on_open() {
    let dir = TempDir::new("stamp");
    let opts = |v: &str| StoreOptions {
        app_version: Some(v.to_owned()),
        ..no_watcher()
    };
    drop(Store::open_with(dir.db(), opts("1.0")).expect("open"));
    let store = Store::open_with(dir.db(), opts("2.0")).expect("reopen");
    assert_eq!(store.meta("created_by").expect("meta"), Some("1.0".into()));
    assert_eq!(
        store.meta("last_opened_by").expect("meta"),
        Some("2.0".into())
    );
    // Stamping is bookkeeping, not a write: the revision stays 0.
    assert_eq!(store.revision().expect("revision"), 0);
}

// ---------------------------------------------------------------- migrations

/// The layout of this build: `MIGRATIONS` is 1, 2.
fn latest() -> u32 {
    qn_store::latest_version(MIGRATIONS).expect("this build's layout")
}

/// This build's steps plus one test step.
const NEXT: &[Migration] = &[
    MIGRATIONS[0],
    MIGRATIONS[1],
    Migration {
        version: 3,
        name: "0003_test",
        sql: "CREATE TABLE extra (x INTEGER NOT NULL);
              INSERT INTO meta (key, value) VALUES ('m3', 'ran');",
    },
];

/// [`NEXT`] plus a second test step.
const AFTER: &[Migration] = &[
    NEXT[0],
    NEXT[1],
    NEXT[2],
    Migration {
        version: 4,
        name: "0004_test",
        sql: "INSERT INTO extra (x) VALUES (4);",
    },
];

fn with_migrations(migrations: &'static [Migration]) -> StoreOptions {
    StoreOptions {
        migrations,
        ..no_watcher()
    }
}

#[test]
fn a_migration_runs_once_and_leaves_one_backup() {
    let dir = TempDir::new("migrate");
    {
        let store = Store::open(dir.db()).expect("open v2");
        assert_eq!(store.report().migrated_from, Some(0));
        // A brand-new file has nothing to back up.
        assert_eq!(store.report().backup, None);
        put(&store, "monitor", json!({"step_s": 10}));
    }
    assert!(dir.files_containing(".bak").is_empty());

    {
        let store = Store::open_with(dir.db(), with_migrations(NEXT)).expect("open v3");
        let report = store.report();
        assert_eq!(report.found_version, 2);
        assert_eq!(report.migrated_from, Some(2));
        let backup = report.backup.clone().expect("backup taken");
        assert_eq!(backup, qn_store::backup_path(&dir.db(), 2));
        assert!(backup.to_string_lossy().ends_with("quakeneko.db.bak-v2"));
        assert_eq!(store.meta("m3").expect("meta"), Some("ran".into()));
        assert_eq!(
            store.section("monitor").expect("read").expect("row").data,
            json!({"step_s": 10})
        );
        // The backup is a complete copy at the old layout.
        let copy = raw(&backup);
        let v: i64 = copy
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .expect("backup version");
        assert_eq!(v, 2);
        let data: String = copy
            .query_row(
                "SELECT data FROM settings WHERE section = 'monitor'",
                [],
                |r| r.get(0),
            )
            .expect("backup row");
        assert_eq!(data, r#"{"step_s":10}"#);
    }
    assert_eq!(raw_user_version(&dir.db()), 3);

    {
        // Already at v3: nothing runs (the INSERT into meta would fail on a
        // second run), no new backup.
        let store = Store::open_with(dir.db(), with_migrations(NEXT)).expect("reopen v3");
        assert_eq!(store.report().migrated_from, None);
        assert_eq!(store.report().backup, None);
        let n: i64 = store
            .read(|c| {
                Ok::<_, StoreError>(c.query_row(
                    "SELECT count(*) FROM meta WHERE key = 'm3'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .expect("count");
        assert_eq!(n, 1);
    }
    assert_eq!(
        dir.files_containing(".bak"),
        [qn_store::backup_path(&dir.db(), 2)]
    );

    {
        let store = Store::open_with(dir.db(), with_migrations(AFTER)).expect("open v4");
        assert_eq!(store.report().migrated_from, Some(3));
    }
    // Only the newest backup is kept.
    assert_eq!(
        dir.files_containing(".bak"),
        [qn_store::backup_path(&dir.db(), 3)]
    );
    assert_eq!(raw_user_version(&dir.db()), 4);
}

#[test]
fn a_failing_migration_rolls_back_and_keeps_the_file_at_its_version() {
    const BROKEN: &[Migration] = &[
        MIGRATIONS[0],
        MIGRATIONS[1],
        Migration {
            version: 3,
            name: "0003_broken",
            sql: "CREATE TABLE ok (x INTEGER); THIS IS NOT SQL;",
        },
    ];
    let dir = TempDir::new("broken-migration");
    drop(Store::open(dir.db()).expect("open v2"));
    let err = Store::open_with(dir.db(), with_migrations(BROKEN)).expect_err("fails");
    assert!(
        matches!(err, StoreError::Migration { version: 3, .. }),
        "{err}"
    );
    assert!(!err.is_corrupt());
    assert_eq!(raw_user_version(&dir.db()), 2);
    let has_ok: i64 = raw(&dir.db())
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'ok'",
            [],
            |r| r.get(0),
        )
        .expect("schema");
    assert_eq!(has_ok, 0, "the step's first statement was rolled back");
    // The file is not renamed and still opens with the current layout.
    assert!(dir.files_containing(".corrupt").is_empty());
    Store::open(dir.db()).expect("still opens");
}

#[test]
fn a_bad_migration_list_is_refused() {
    const GAP: &[Migration] = &[Migration {
        version: 2,
        name: "0002_gap",
        sql: "",
    }];
    let err = Store::in_memory_with(with_migrations(GAP)).expect_err("gap");
    assert!(matches!(err, StoreError::BadMigrations(_)));
    let err = Store::in_memory_with(with_migrations(&[])).expect_err("empty");
    assert!(matches!(err, StoreError::BadMigrations(_)));
    assert_eq!(qn_store::latest_version(AFTER).expect("v4"), 4);
}

// ---------------------------------------------------------------- failure modes

#[test]
fn a_newer_user_version_opens_read_only_and_refuses_writes() {
    let dir = TempDir::new("newer");
    {
        let store = Store::open(dir.db()).expect("open");
        put(&store, "monitor", json!({"step_s": 10}));
    }
    raw(&dir.db())
        .pragma_update(None, "user_version", 99)
        .expect("bump user_version");

    let store = Store::open(dir.db()).expect("open newer");
    assert!(store.is_read_only());
    assert_eq!(
        store.report().read_only,
        Some(NewerDatabase {
            found: 99,
            known: 2
        })
    );
    assert_eq!(store.report().migrated_from, None);

    let err = store
        .write(|tx| tx.put_section("monitor", 1, &json!({"step_s": 1})))
        .expect_err("write refused");
    assert!(
        matches!(
            err,
            StoreError::ReadOnly {
                found: 99,
                known: 2
            }
        ),
        "{err}"
    );
    assert!(matches!(
        store.clear_caches(),
        Err(StoreError::ReadOnly { .. })
    ));
    // Reads still work, from the stored data.
    assert_eq!(
        store.section("monitor").expect("read").expect("row").data,
        json!({"step_s": 10})
    );
    drop(store);
    assert_eq!(raw_user_version(&dir.db()), 99);
    assert!(dir.files_containing(".bak").is_empty());
    assert_eq!(
        peek(dir.db(), "monitor"),
        Some(json!({"step_s": 10})),
        "the file is untouched"
    );
}

#[test]
fn a_corrupt_file_is_renamed_and_a_fresh_db_opens() {
    let dir = TempDir::new("corrupt");
    let garbage: Vec<u8> = b"this is not an SQLite database. "
        .iter()
        .copied()
        .cycle()
        .take(8192)
        .collect();
    fs::write(dir.db(), &garbage).expect("write garbage");

    let store = Store::open(dir.db()).expect("open after corruption");
    let renamed = store.report().corrupt_renamed.clone().expect("renamed");
    let name = renamed
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    assert!(name.starts_with("quakeneko.db.corrupt-"), "{name}");
    assert_eq!(fs::read(&renamed).expect("read renamed"), garbage);

    assert_eq!(store.revision().expect("revision"), 0);
    put(&store, "monitor", json!({"step_s": 10}));
    drop(store);

    let store = Store::open(dir.db()).expect("reopen");
    assert_eq!(store.report().corrupt_renamed, None);
    assert_eq!(store.revision().expect("revision"), 1);
    // Renamed once, not again on a healthy reopen.
    assert_eq!(dir.files_containing(".corrupt-"), [renamed]);
}

#[test]
fn a_damaged_page_counts_as_corrupt() {
    // A real header with a truncated, zero-filled body: SQLite reports
    // SQLITE_CORRUPT or SQLITE_NOTADB, never a panic.
    let dir = TempDir::new("damaged");
    {
        let store = Store::open(dir.db()).expect("open");
        put(&store, "monitor", json!({"step_s": 10}));
    }
    // Fold the WAL into the main file so the damage below is what SQLite reads.
    raw(&dir.db())
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode = DELETE;")
        .expect("checkpoint");
    let mut bytes = fs::read(dir.db()).expect("read db");
    assert!(bytes.len() > 4096);
    for b in &mut bytes[100..4096] {
        *b = 0xA5;
    }
    fs::write(dir.db(), &bytes).expect("damage");

    let store = Store::open(dir.db()).expect("open damaged");
    assert!(store.report().corrupt_renamed.is_some());
    assert_eq!(store.section("monitor").expect("read"), None);
}

// ---------------------------------------------------------------- writes and changes

#[test]
fn revision_grows_by_one_per_write() {
    let dir = TempDir::new("revision");
    let store = Store::open_with(dir.db(), no_watcher()).expect("open");
    let rx = store.subscribe();
    assert_eq!(store.revision().expect("revision"), 0);

    assert_eq!(put(&store, "monitor", json!({"step_s": 1})), 1);
    assert_eq!(put(&store, "display", json!({"row_height": 40})), 2);
    // A write that changes no section still counts.
    store
        .write(|tx| tx.set_meta("migrated.window-state.json", "1"))
        .expect("meta write");
    assert_eq!(put(&store, "monitor", json!({"step_s": 2})), 4);

    assert_eq!(store.revision().expect("revision"), 4);
    let revisions: Vec<u64> = rx.try_iter().map(|c| c.revision).collect();
    assert_eq!(revisions, [1, 2, 3, 4]);
    assert_eq!(
        store
            .section("monitor")
            .expect("read")
            .expect("row")
            .revision,
        4
    );
    assert_eq!(
        store
            .section("display")
            .expect("read")
            .expect("row")
            .revision,
        2
    );
}

#[test]
fn a_commit_sends_one_change_listing_what_was_touched() {
    let store = Store::in_memory().expect("memory");
    let a = store.subscribe();
    let b = store.subscribe();
    store
        .write(|tx| {
            tx.put_section("sources", 1, &json!({"sources": []}))?;
            tx.put_section("monitor", 1, &json!({}))?;
            tx.put_section("sources", 1, &json!({"sources": [1]}))?;
            tx.execute(
                "INSERT INTO cache_seedlink_streams VALUES ('h:18000', 0, 0, '[]')",
                [],
            )?;
            tx.touch_table("cache_seedlink_streams");
            Ok::<_, StoreError>(())
        })
        .expect("write");
    let expected = StoreChange {
        revision: 1,
        sections: vec!["monitor".into(), "sources".into()],
        tables: vec!["cache_seedlink_streams".into()],
        origin: ChangeOrigin::Local,
    };
    for rx in [&a, &b] {
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            std::slice::from_ref(&expected)
        );
    }
    // A dropped subscriber does not break later broadcasts.
    drop(b);
    put(&store, "monitor", json!({}));
    assert_eq!(a.try_iter().count(), 1);
}

#[test]
fn a_rolled_back_write_sends_no_store_change() {
    let store = Store::in_memory().expect("memory");
    let rx = store.subscribe();

    let result: Result<(), TestError> = store.write(|tx| {
        tx.put_section("monitor", 1, &json!({"step_s": 5}))?;
        Err(TestError::Abort)
    });
    assert!(matches!(result, Err(TestError::Abort)));
    assert!(rx.try_recv().is_err());
    assert_eq!(store.revision().expect("revision"), 0);
    assert_eq!(store.section("monitor").expect("read"), None);

    // A store error inside the closure rolls back the same way.
    let result: Result<(), TestError> = store.write(|tx| {
        tx.put_section("monitor", 1, &json!({"step_s": 5}))?;
        tx.put_section("monitor", 1, &json!([1, 2]))?;
        Ok(())
    });
    assert!(matches!(
        result,
        Err(TestError::Store(StoreError::NotAnObject { .. }))
    ));
    assert!(rx.try_recv().is_err());

    // A panic inside the closure rolls back too, and the store keeps working.
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _: Result<(), StoreError> = store.write(|tx| {
            tx.put_section("monitor", 1, &json!({"step_s": 5}))?;
            panic!("closure panics mid-write");
        });
    }));
    assert!(panicked.is_err());
    assert!(rx.try_recv().is_err());
    assert_eq!(store.section("monitor").expect("read"), None);
    assert_eq!(put(&store, "monitor", json!({"step_s": 6})), 1);
    assert_eq!(rx.try_iter().count(), 1);
}

#[test]
fn write_helpers_refuse_bad_input() {
    let store = Store::in_memory().expect("memory");
    let err = store
        .write(|tx| tx.put_section("monitor", 1, &json!("text")))
        .expect_err("not an object");
    assert!(matches!(err, StoreError::NotAnObject { ref section } if section == "monitor"));
    let err = store
        .write(|tx| tx.set_meta("revision", "100"))
        .expect_err("reserved");
    assert!(matches!(err, StoreError::ReservedMetaKey(_)));
    assert_eq!(store.revision().expect("revision"), 0);
}

#[test]
fn delete_section_reports_whether_it_existed() {
    let store = Store::in_memory().expect("memory");
    put(&store, "map", json!({"base": "terrain"}));
    let rx = store.subscribe();
    let existed = store.write(|tx| tx.delete_section("map")).expect("delete");
    assert!(existed);
    assert_eq!(rx.try_recv().expect("change").sections, ["map"]);
    let existed = store
        .write(|tx| tx.delete_section("map"))
        .expect("delete again");
    assert!(!existed);
    assert!(rx.try_recv().expect("change").sections.is_empty());
    assert_eq!(store.section("map").expect("read"), None);
}

#[test]
fn clear_caches_empties_every_cache_table() {
    let dir = TempDir::new("caches");
    let store = Store::open_with(dir.db(), no_watcher()).expect("open");
    put(&store, "monitor", json!({"step_s": 1}));
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO cache_seedlink_streams VALUES ('a:18000', 1, 2, '[]'), ('b:18000', 1, 2, '[]')",
                [],
            )?;
            Ok::<_, StoreError>(())
        })
        .expect("fill cache");
    let rx = store.subscribe();
    let cleared = store.clear_caches().expect("clear");
    assert_eq!(cleared, ["cache_seedlink_streams"]);
    let change = rx.try_recv().expect("change");
    assert_eq!(change.tables, ["cache_seedlink_streams"]);
    assert!(change.sections.is_empty());
    let n: i64 = store
        .read(|c| {
            Ok::<_, StoreError>(c.query_row(
                "SELECT count(*) FROM cache_seedlink_streams",
                [],
                |r| r.get(0),
            )?)
        })
        .expect("count");
    assert_eq!(n, 0);
    assert!(store.section("monitor").expect("read").is_some());
}

#[test]
fn readers_serve_concurrent_reads_while_writing() {
    let dir = TempDir::new("readers");
    let store = Store::open_with(dir.db(), no_watcher()).expect("open");
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let store = store.clone();
            thread::spawn(move || {
                let mut last = 0;
                for _ in 0..100 {
                    let rev = store.revision().expect("read");
                    assert!(rev >= last, "revision went back: {last} -> {rev}");
                    last = rev;
                }
            })
        })
        .collect();
    for i in 0..50 {
        put(&store, "monitor", json!({ "step_s": i }));
    }
    for r in readers {
        r.join().expect("reader thread");
    }
    assert_eq!(store.revision().expect("revision"), 50);
}

// ---------------------------------------------------------------- data_version

#[test]
fn a_write_through_a_second_connection_is_seen_through_data_version() {
    let dir = TempDir::new("external");
    let store = Store::open_with(dir.db(), no_watcher()).expect("open");
    let rx = store.subscribe();
    assert_eq!(store.check_external().expect("check"), None);

    let other = raw(&dir.db());
    other
        .execute_batch(
            "BEGIN;
             INSERT INTO settings (section, schema, data, revision, updated_at)
                 VALUES ('display', 1, '{\"row_height\":40}', 1, 0);
             INSERT INTO meta (key, value) VALUES ('revision', '1');
             COMMIT;",
        )
        .expect("external write");

    let change = store.check_external().expect("check").expect("seen");
    assert_eq!(change.origin, ChangeOrigin::External);
    assert_eq!(change.revision, 1);
    assert_eq!(change.sections, ["display"]);
    assert_eq!(change.tables, ["cache_seedlink_streams", "response_epochs"]);
    assert_eq!(rx.try_recv().expect("broadcast"), change);
    assert_eq!(store.check_external().expect("check again"), None);
    assert_eq!(
        store.section("display").expect("read").expect("row").data,
        json!({"row_height": 40})
    );
}

#[test]
fn an_external_write_is_broadcast_before_the_next_local_write() {
    let dir = TempDir::new("external-then-local");
    let store = Store::open_with(dir.db(), no_watcher()).expect("open");
    let rx = store.subscribe();
    raw(&dir.db())
        .execute_batch(
            "INSERT INTO settings VALUES ('sources', 1, '{\"sources\":[]}', 1, 0);
             INSERT INTO meta (key, value) VALUES ('revision', '1');",
        )
        .expect("external write");

    // The local write continues from the external revision.
    assert_eq!(put(&store, "monitor", json!({})), 2);
    let changes: Vec<StoreChange> = rx.try_iter().collect();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert_eq!(changes[0].origin, ChangeOrigin::External);
    assert_eq!(changes[0].sections, ["sources"]);
    assert_eq!(changes[0].revision, 1);
    assert_eq!(changes[1].origin, ChangeOrigin::Local);
    assert_eq!(changes[1].sections, ["monitor"]);
    assert_eq!(changes[1].revision, 2);
}

#[test]
fn the_watcher_reports_writes_from_another_store() {
    let dir = TempDir::new("watcher");
    let fast = StoreOptions {
        watch_interval: Some(Duration::from_millis(20)),
        ..StoreOptions::default()
    };
    let watched = Store::open_with(dir.db(), fast).expect("open watched");
    let rx = watched.subscribe();
    // Another process: a second store on the same file.
    let other = Store::open_with(dir.db(), no_watcher()).expect("open other");
    put(&other, "subscriptions", json!({"pinned": ["JP.YOJ..BHZ"]}));

    let change = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("watcher saw the write");
    assert_eq!(change.origin, ChangeOrigin::External);
    assert_eq!(change.revision, 1);
    assert_eq!(change.sections, ["subscriptions"]);
    assert_eq!(watched.revision().expect("revision"), 1);
}

// ---------------------------------------------------------------- peek

#[test]
fn peek_on_a_missing_file_gives_none() {
    let dir = TempDir::new("peek");
    assert_eq!(peek(dir.db(), "general"), None);
    assert!(!dir.db().exists(), "peek must not create the file");

    let store = Store::open(dir.db()).expect("open");
    put(&store, "general", json!({"hardware_acceleration": false}));
    // Works while the store is open (WAL), and for a missing section.
    assert_eq!(
        peek(dir.db(), "general"),
        Some(json!({"hardware_acceleration": false}))
    );
    assert_eq!(peek(dir.db(), "window"), None);
    drop(store);

    fs::write(dir.0.join("garbage.db"), b"not a database").expect("garbage");
    assert_eq!(peek(dir.0.join("garbage.db"), "general"), None);
}

// ---------------------------------------------------------------- sections

#[test]
fn unknown_json_fields_survive_a_write() {
    let store = Store::in_memory().expect("memory");
    let stored = json!({"step_s": 30, "auto": true, "future": {"x": [1, 2]}});
    store
        .write(|tx| tx.put_section("monitor", 2, &stored))
        .expect("seed");

    store
        .write(|tx| {
            MONITOR.save(
                tx,
                &Monitor {
                    step_s: 60,
                    auto: false,
                },
            )
        })
        .expect("save");
    let row = store.section("monitor").expect("read").expect("row");
    assert_eq!(
        row.data,
        json!({"step_s": 60, "auto": false, "future": {"x": [1, 2]}})
    );
    assert_eq!(row.schema, 2);

    // Export writes every known field and keeps the unknown one.
    let exported = store
        .read(|c| MONITOR.export(c, &ExportOptions::default()))
        .expect("export");
    assert_eq!(exported, row.data);

    // A merge import keeps local unknown fields and adds the file's.
    store
        .write(|tx| {
            PREFS.save(
                tx,
                &Prefs {
                    channels: BTreeMap::from([("A".into(), 1)]),
                },
            )
        })
        .expect("prefs");
    store
        .write(|tx| {
            tx.put_section(
                "channel_prefs",
                1,
                &json!({"channels": {"A": 1}, "local_x": 1}),
            )
        })
        .expect("prefs extra");
    store
        .write(|tx| {
            PREFS.import(
                tx,
                json!({"channels": {"B": 2}, "file_x": 2}),
                ImportMode::Merge,
            )
        })
        .expect("merge");
    assert_eq!(
        store
            .section("channel_prefs")
            .expect("read")
            .expect("row")
            .data,
        json!({"channels": {"A": 1, "B": 2}, "local_x": 1, "file_x": 2})
    );
}

#[test]
fn json_section_load_uses_defaults_and_reports_why() {
    let store = Store::in_memory().expect("memory");
    let loaded = store.read(|c| MONITOR.load(c)).expect("load");
    assert_eq!(loaded.value, Monitor::default());
    assert_eq!(loaded.revision, None);
    assert_eq!(loaded.fallback, None);

    // Older schema: migrated in memory.
    store
        .write(|tx| tx.put_section("monitor", 1, &json!({"step": 15, "auto": false})))
        .expect("seed v1");
    let loaded = store.read(|c| MONITOR.load(c)).expect("load v1");
    assert_eq!(
        loaded.value,
        Monitor {
            step_s: 15,
            auto: false
        }
    );
    assert_eq!(loaded.revision, Some(1));
    // Saving writes the current schema.
    store
        .write(|tx| MONITOR.save(tx, &loaded.value))
        .expect("save");
    let row = store.section("monitor").expect("read").expect("row");
    assert_eq!(
        (row.schema, row.data),
        (2, json!({"step_s": 15, "auto": false}))
    );

    // Data that does not deserialize: defaults, and the next save repairs it.
    store
        .write(|tx| tx.put_section("monitor", 2, &json!({"step_s": "fast", "keep": 1})))
        .expect("seed invalid");
    let loaded = store.read(|c| MONITOR.load(c)).expect("load invalid");
    assert_eq!(loaded.value, Monitor::default());
    assert!(matches!(loaded.fallback, Some(Fallback::Invalid(_))));
    assert!(!loaded.read_only());
    store
        .write(|tx| MONITOR.save(tx, &loaded.value))
        .expect("repair");
    assert_eq!(
        store.section("monitor").expect("read").expect("row").data,
        json!({"step_s": 30, "auto": true, "keep": 1})
    );
}

#[test]
fn a_section_with_a_newer_schema_is_kept_untouched() {
    let store = Store::in_memory().expect("memory");
    let newer = json!({"step_s": 5, "new_field": true});
    store
        .write(|tx| tx.put_section("monitor", 3, &newer))
        .expect("seed newer");

    let loaded = store.read(|c| MONITOR.load(c)).expect("load");
    assert!(loaded.read_only());
    assert_eq!(loaded.fallback, Some(Fallback::NewerSchema { found: 3 }));
    assert_eq!(loaded.value, Monitor::default());

    let err = store
        .write(|tx| MONITOR.save(tx, &Monitor::default()))
        .expect_err("save refused");
    assert!(matches!(
        err,
        StoreError::Section {
            source: SectionError::NewerSchema { found: 3, known: 2 },
            ..
        }
    ));
    assert!(
        store
            .read(|c| MONITOR.export(c, &ExportOptions::default()))
            .is_err()
    );
    let preview = store
        .read(|c| MONITOR.preview(c, &json!({"step_s": 10}), ImportMode::Overwrite))
        .expect("preview");
    assert!(
        preview
            .problems
            .iter()
            .any(|p| p.code == ProblemCode::NewerSchema)
    );
    let row = store.section("monitor").expect("read").expect("row");
    assert_eq!((row.schema, row.data), (3, newer));
}

#[test]
fn json_section_codec_validates_previews_and_imports() {
    let store = Store::in_memory().expect("memory");
    let codec: &dyn SectionCodec = &MONITOR;
    assert_eq!(codec.name(), "monitor");
    assert_eq!(codec.schema(), 2);
    assert!(codec.default_export());
    assert_eq!(codec.default_mode(), ImportMode::Overwrite);
    assert_eq!(codec.summary(&json!({"step_s": 45})), "step 45 s");
    assert_eq!(codec.summary(&json!("junk")), "monitor");

    // migrate: same schema passes, older steps, newer refused.
    assert_eq!(
        codec.migrate(1, json!({"step": 7})).expect("migrate"),
        json!({"step_s": 7})
    );
    assert_eq!(
        codec.migrate(2, json!({"a": 1})).expect("same"),
        json!({"a": 1})
    );
    assert!(matches!(
        codec.migrate(3, json!({})),
        Err(SectionError::NewerSchema { found: 3, known: 2 })
    ));

    // validate
    assert!(codec.validate(&json!({"step_s": 10})).is_ok());
    let problems = codec.validate(&json!([1])).expect_err("not an object");
    assert_eq!(problems[0].code, ProblemCode::InvalidSection);
    let problems = codec.validate(&json!({"step_s": 0})).expect_err("range");
    assert_eq!(
        problems,
        [
            Problem::new(ProblemCode::InvalidValue, "must be between 1 and 3600")
                .with_section("monitor")
                .at("step_s")
        ]
    );
    let problems = codec.validate(&json!({"step_s": "x"})).expect_err("type");
    assert_eq!(problems[0].code, ProblemCode::InvalidValue);

    // preview against the defaults
    let preview = store
        .read(|c| {
            codec.preview(
                c,
                &json!({"step_s": 10, "auto": true}),
                ImportMode::Overwrite,
            )
        })
        .expect("preview");
    assert!(preview.problems.is_empty());
    assert_eq!(preview.diff, SectionDiff::Fields(vec!["step_s".into()]));
    let preview = store
        .read(|c| codec.preview(c, &json!({"step_s": 10}), ImportMode::Merge))
        .expect("preview merge");
    assert!(
        preview
            .problems
            .iter()
            .any(|p| p.code == ProblemCode::InvalidSection),
        "merge is not allowed for monitor"
    );
    let preview = store
        .read(|c| codec.preview(c, &json!({"step_s": 0}), ImportMode::Overwrite))
        .expect("preview invalid");
    assert_eq!(preview.problems.len(), 1);
    assert!(preview.diff.is_empty());

    // import: overwrite replaces the document (defaults filled in)
    let counts = store
        .write(|tx| {
            codec.import(
                tx,
                json!({"step_s": 10, "extra": "x"}),
                ImportMode::Overwrite,
            )
        })
        .expect("import");
    assert_eq!(
        counts,
        ImportCounts {
            changed: 1,
            ..ImportCounts::default()
        }
    );
    assert_eq!(
        store.section("monitor").expect("read").expect("row").data,
        json!({"step_s": 10, "auto": true, "extra": "x"})
    );
    // skip changes nothing; a disallowed mode is refused
    let rev = store.revision().expect("revision");
    let counts = store
        .write(|tx| codec.import(tx, json!({"step_s": 99}), ImportMode::Skip))
        .expect("skip");
    assert_eq!(counts, ImportCounts::default());
    assert_eq!(
        store
            .section("monitor")
            .expect("read")
            .expect("row")
            .revision,
        rev
    );
    assert!(
        store
            .write(|tx| codec.import(tx, json!({"step_s": 99}), ImportMode::Merge))
            .is_err()
    );

    // Export, then overwrite with the export: the data is unchanged.
    let before = store.section("monitor").expect("read").expect("row");
    let exported = store
        .read(|c| codec.export(c, &ExportOptions::default()))
        .expect("export");
    let counts = store
        .write(|tx| codec.import(tx, exported, ImportMode::Overwrite))
        .expect("round trip");
    assert_eq!(counts.unchanged, 1);
    let after = store.section("monitor").expect("read").expect("row");
    assert_eq!((after.schema, after.data), (before.schema, before.data));
}

#[test]
fn keyed_json_sections_merge_and_count_per_key() {
    let store = Store::in_memory().expect("memory");
    let codec: &dyn SectionCodec = &PREFS;
    assert_eq!(codec.default_mode(), ImportMode::Merge);
    store
        .write(|tx| {
            PREFS.save(
                tx,
                &Prefs {
                    channels: BTreeMap::from([("A".into(), 1), ("B".into(), 2)]),
                },
            )
        })
        .expect("seed");
    let incoming = json!({"channels": {"B": 20, "C": 3}});

    let merge = store
        .read(|c| codec.preview(c, &incoming, ImportMode::Merge))
        .expect("preview merge");
    let want_merge = ImportCounts {
        added: 1,
        changed: 1,
        removed: 0,
        unchanged: 0,
    };
    assert_eq!(merge.diff, SectionDiff::Keyed(want_merge));
    let overwrite = store
        .read(|c| codec.preview(c, &incoming, ImportMode::Overwrite))
        .expect("preview overwrite");
    assert_eq!(
        overwrite.diff,
        SectionDiff::Keyed(ImportCounts {
            added: 1,
            changed: 1,
            removed: 1,
            unchanged: 0,
        })
    );

    let counts = store
        .write(|tx| codec.import(tx, incoming.clone(), ImportMode::Merge))
        .expect("merge");
    assert_eq!(counts, want_merge);
    let loaded = store.read(|c| PREFS.load(c)).expect("load");
    assert_eq!(
        loaded.value.channels,
        BTreeMap::from([("A".into(), 1), ("B".into(), 20), ("C".into(), 3)])
    );

    store
        .write(|tx| codec.import(tx, incoming, ImportMode::Overwrite))
        .expect("overwrite");
    let loaded = store.read(|c| PREFS.load(c)).expect("load");
    assert_eq!(
        loaded.value.channels,
        BTreeMap::from([("B".into(), 20), ("C".into(), 3)])
    );
}

// ---------------------------------------------------------------- merges

#[derive(Debug, Clone, PartialEq)]
struct Source {
    id: &'static str,
    name: &'static str,
}

fn src(id: &'static str, name: &'static str) -> Source {
    Source { id, name }
}

#[test]
fn merge_by_key_keeps_local_only_keys_and_lets_the_incoming_side_win() {
    let local = vec![src("a", "A"), src("b", "B"), src("c", "C")];
    let incoming = vec![src("d", "D"), src("b", "B2"), src("c", "C"), src("e", "E")];
    let merged = merge_by_key(local, incoming, |s| s.id);
    assert_eq!(
        merged.value,
        [
            src("a", "A"),
            src("b", "B2"),
            src("c", "C"),
            src("d", "D"),
            src("e", "E")
        ]
    );
    assert_eq!(
        merged.counts,
        ImportCounts {
            added: 2,
            changed: 1,
            removed: 0,
            unchanged: 1
        }
    );

    let empty = merge_by_key(Vec::<Source>::new(), vec![src("x", "X")], |s| s.id);
    assert_eq!(empty.value, [src("x", "X")]);
    let keep = merge_by_key(vec![src("x", "X")], Vec::new(), |s| s.id);
    assert_eq!(keep.value, [src("x", "X")]);
    assert!(keep.counts.is_noop());
}

#[test]
fn diff_by_key_counts_an_overwrite() {
    let local = [src("a", "A"), src("b", "B"), src("c", "C")];
    let incoming = [src("b", "B2"), src("c", "C"), src("d", "D")];
    assert_eq!(
        diff_by_key(&local, &incoming, |s| s.id),
        ImportCounts {
            added: 1,
            changed: 1,
            removed: 1,
            unchanged: 1
        }
    );
    assert!(diff_by_key(&local, &local, |s| s.id).is_noop());
}

#[test]
fn merge_maps_keeps_local_only_keys_and_lets_the_incoming_side_win() {
    let local = BTreeMap::from([("zoom_in", "="), ("zoom_out", "-"), ("pan", "p")]);
    let incoming = BTreeMap::from([("zoom_in", "+"), ("pan", "p"), ("pick_p", "1")]);
    let merged = merge_maps(local.clone(), incoming.clone());
    assert_eq!(
        merged.value,
        BTreeMap::from([
            ("zoom_in", "+"),
            ("zoom_out", "-"),
            ("pan", "p"),
            ("pick_p", "1")
        ])
    );
    assert_eq!(
        merged.counts,
        ImportCounts {
            added: 1,
            changed: 1,
            removed: 0,
            unchanged: 1
        }
    );
    assert_eq!(
        diff_maps(&local, &incoming),
        ImportCounts {
            added: 1,
            changed: 1,
            removed: 1,
            unchanged: 1
        }
    );
}

#[test]
fn field_diff_lists_differing_top_level_fields() {
    let a = json!({"a": 1, "b": {"x": 1}, "c": 3});
    let b = json!({"a": 1, "b": {"x": 2}, "d": 4});
    assert_eq!(field_diff(&a, &b), ["b", "c", "d"]);
    assert!(field_diff(&a, &a).is_empty());
    assert_eq!(field_diff(&json!(null), &json!({"a": 1})), ["a"]);
}

#[test]
fn wire_names_match_the_settings_format() {
    assert_eq!(
        serde_json::to_value(ImportMode::Overwrite).expect("ser"),
        json!("overwrite")
    );
    assert_eq!(
        serde_json::to_value(ProblemCode::NotGzipOrJson).expect("ser"),
        json!("not_gzip_or_json")
    );
    let p = Problem::new(
        ProblemCode::InvalidValue,
        "must be between 1 and 3600, got 0",
    )
    .with_section("sources")
    .at("sources[2].poll_secs");
    assert_eq!(
        serde_json::to_value(&p).expect("ser"),
        json!({
            "code": "invalid_value",
            "section": "sources",
            "path": "sources[2].poll_secs",
            "message": "must be between 1 and 3600, got 0"
        })
    );
    assert!(ProblemCode::UnknownSection.is_warning());
    assert!(!ProblemCode::NewerSchema.is_warning());
    assert_eq!(
        serde_json::to_value(ChangeOrigin::External).expect("ser"),
        json!("external")
    );
}

// ---------------------------------------------------------------- layout 2

#[test]
fn layout_2_adds_response_epochs_with_origin() {
    let store = Store::in_memory().expect("memory");
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO response_epochs (net, sta, loc, cha, start_ms, end_ms, start_s,
                     end_s, format, source_file, stage_count, sensitivity, input_units,
                     epoch_json, updated_at)
                 VALUES ('TW', 'NACB', '', 'BHZ', 0, NULL, 0.0, NULL, 'resp', 'RESP.x', 3,
                     1.0e9, 'M/S', '{}', 1)",
                [],
            )?;
            Ok::<_, StoreError>(())
        })
        .expect("insert");
    let origin: String = store
        .read(|c| {
            Ok::<_, StoreError>(c.query_row(
                "SELECT origin FROM response_epochs WHERE sta = 'NACB'",
                [],
                |r| r.get(0),
            )?)
        })
        .expect("origin");
    assert_eq!(origin, "user", "a row without origin is a user row");
    let refused = store.write(|tx| {
        tx.execute(
            "UPDATE response_epochs SET origin = 'somewhere' WHERE sta = 'NACB'",
            [],
        )?;
        Ok::<_, StoreError>(())
    });
    assert!(refused.is_err(), "origin is user or fdsn");
    let indexes: Vec<String> = store
        .read(|c| {
            let mut stmt = c.prepare(
                "SELECT name FROM sqlite_schema
                 WHERE type = 'index' AND tbl_name = 'response_epochs' AND sql IS NOT NULL
                 ORDER BY name",
            )?;
            let names = stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Ok::<_, StoreError>(names)
        })
        .expect("indexes");
    assert_eq!(
        indexes,
        ["idx_response_epochs_nsc", "idx_response_epochs_nslc_start"]
    );
}

#[test]
fn a_layout_1_file_migrates_to_layout_2_after_a_backup() {
    const V1: &[Migration] = &[MIGRATIONS[0]];
    let dir = TempDir::new("layout-1");
    {
        let store = Store::open_with(dir.db(), with_migrations(V1)).expect("open v1");
        put(&store, "monitor", json!({"step_s": 10}));
    }
    assert_eq!(raw_user_version(&dir.db()), 1);
    let store = Store::open(dir.db()).expect("open v2");
    assert_eq!(store.report().found_version, 1);
    assert_eq!(store.report().migrated_from, Some(1));
    assert_eq!(
        store.report().backup,
        Some(qn_store::backup_path(&dir.db(), 1))
    );
    assert_eq!(
        store.section("monitor").expect("read").expect("row").data,
        json!({"step_s": 10})
    );
    let rows: i64 = store
        .read(|c| {
            Ok::<_, StoreError>(
                c.query_row("SELECT count(*) FROM response_epochs", [], |r| r.get(0))?,
            )
        })
        .expect("table");
    assert_eq!(rows, 0);
    drop(store);
    assert_eq!(raw_user_version(&dir.db()), 2);
}

// ---------------------------------------------------------------- old files

/// An old WAL-mode file with `rows` rows in `old(x)`, written with automatic
/// checkpoints off, so the rows live only in its `-wal` while `keep` is open.
fn old_wal_file(path: &Path, rows: i64) -> Connection {
    let conn = Connection::open(path).expect("open old file");
    let mode: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))
        .expect("wal");
    assert_eq!(mode, "wal");
    conn.pragma_update(None, "wal_autocheckpoint", 0)
        .expect("no checkpoints");
    conn.execute_batch("CREATE TABLE old (x INTEGER NOT NULL);")
        .expect("table");
    for x in 0..rows {
        conn.execute("INSERT INTO old (x) VALUES (?1)", [x])
            .expect("row");
    }
    conn
}

fn attached_names(store: &Store) -> Vec<String> {
    store
        .read(|c| {
            let mut stmt = c.prepare("SELECT name FROM pragma_database_list ORDER BY seq")?;
            let names = stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Ok::<_, StoreError>(names)
        })
        .expect("databases")
}

#[test]
fn write_attached_copies_from_an_old_file_and_detaches() {
    let dir = TempDir::new("attach");
    let old = dir.0.join("old.db");
    let keep = old_wal_file(&old, 5);
    // Copy the file and its WAL while the writer is still open: the copy
    // holds no checkpointed rows, only the WAL does.
    let copy = dir.0.join("copy.db");
    fs::copy(&old, &copy).expect("copy db");
    fs::copy(dir.0.join("old.db-wal"), dir.0.join("copy.db-wal")).expect("copy wal");
    drop(keep);

    let store = Store::open_with(
        dir.db(),
        StoreOptions {
            readers: 0,
            ..no_watcher()
        },
    )
    .expect("open");
    let rx = store.subscribe();
    let copied = store
        .write_attached(&copy, "legacy", |tx| {
            tx.execute_batch("CREATE TABLE copied (x INTEGER NOT NULL);")?;
            let n = tx.execute("INSERT INTO copied (x) SELECT x FROM legacy.old", [])?;
            tx.mark_migrated("old.db", "5 rows")?;
            tx.touch_table("copied");
            Ok::<_, StoreError>(n)
        })
        .expect("attached write");
    assert_eq!(copied, 5, "the rows only the WAL held are read");
    assert_eq!(
        store.migrated("old.db").expect("meta"),
        Some("5 rows".into())
    );
    assert_eq!(qn_store::migrated_key("old.db"), "migrated.old.db");
    let change = rx.try_recv().expect("broadcast");
    assert_eq!(change.tables, ["copied"]);
    assert_eq!(attached_names(&store), ["main"], "detached after the write");

    // A failing write rolls back and still detaches.
    let err = store
        .write_attached(&copy, "legacy", |tx| {
            tx.execute("INSERT INTO copied (x) SELECT x FROM legacy.old", [])?;
            tx.execute("SELECT * FROM legacy.missing", [])?;
            Ok::<_, StoreError>(())
        })
        .expect_err("fails");
    assert!(matches!(err, StoreError::Sqlite(_)), "{err}");
    let n: i64 = store
        .read(|c| {
            Ok::<_, StoreError>(c.query_row("SELECT count(*) FROM copied", [], |r| r.get(0))?)
        })
        .expect("count");
    assert_eq!(n, 5, "the failed write left nothing");
    assert_eq!(attached_names(&store), ["main"]);
    assert!(rx.try_recv().is_err(), "a failed write sends nothing");

    // A file that is not a database fails before any write.
    let garbage = dir.0.join("garbage.db");
    fs::write(&garbage, vec![b'x'; 4096]).expect("garbage");
    let err = store
        .write_attached(&garbage, "legacy", |tx| {
            tx.execute("INSERT INTO copied (x) SELECT x FROM legacy.old", [])?;
            Ok::<_, StoreError>(())
        })
        .expect_err("not a database");
    assert!(err.is_corrupt(), "{err}");
    assert_eq!(attached_names(&store), ["main"]);
    assert_eq!(store.migrated("garbage.db").expect("meta"), None);
}

#[test]
fn write_attached_is_refused_on_a_read_only_store() {
    let dir = TempDir::new("attach-read-only");
    drop(Store::open(dir.db()).expect("open"));
    raw(&dir.db())
        .pragma_update(None, "user_version", 99)
        .expect("bump user_version");
    let store = Store::open_with(dir.db(), no_watcher()).expect("open newer");
    let err = store
        .write_attached(&dir.0.join("old.db"), "legacy", |_tx| {
            Ok::<_, StoreError>(())
        })
        .expect_err("refused");
    assert!(matches!(err, StoreError::ReadOnly { .. }), "{err}");
    assert!(
        !dir.0.join("old.db").exists(),
        "nothing was attached or created"
    );
}
