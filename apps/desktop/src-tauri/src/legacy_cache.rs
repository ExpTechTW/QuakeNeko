//! The one-time cleanup of the cache directory (docs/STATE.md P21).
//!
//! - **`<app_cache_dir>/seedlink_streams/`**, the `INFO STREAMS` cache of
//!   builds before P17. The store's `cache_seedlink_streams` table replaced
//!   it, and a cache can be fetched again, so it is deleted.
//! - **`<app_cache_dir>/responses.db-wal`, `-shm` and `responses/`** (D27),
//!   left behind by an old move of `responses.db` that renamed only the main
//!   file. The WAL may hold epochs the user imported, which cannot be
//!   replayed safely without the database they belong to. So they are
//!   moved, not deleted, into `<app_data_dir>/legacy-backup/<YYYYMMDD>/`:
//!   copied, synced to disk, and only then removed. On any error the
//!   originals stay where they are, a partial copy is removed, and the next
//!   start tries again. While `<app_cache_dir>/responses.db` exists they are
//!   its sidecars, which the P15 migration reads, and they are left alone.
//!
//! Only the windowed app runs it: the check modes never touch the user's
//! files.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The `INFO STREAMS` cache of builds before P17, under the cache directory.
pub(crate) const SEEDLINK_STREAMS_DIR: &str = "seedlink_streams";
/// Where the D27 leftovers go, under the app data directory.
pub(crate) const BACKUP_DIR: &str = "legacy-backup";
/// The database whose sidecars the leftovers would be.
const RESPONSES_DB: &str = "responses.db";
/// The D27 leftovers, under the cache directory.
const D27_LEFTOVERS: [&str; 3] = ["responses.db-wal", "responses.db-shm", "responses"];

/// Deletes `<cache_dir>/seedlink_streams/`. Returns whether it was there.
pub(crate) fn delete_seedlink_streams(cache_dir: &Path) -> io::Result<bool> {
    let dir = cache_dir.join(SEEDLINK_STREAMS_DIR);
    match fs::symlink_metadata(&dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(&dir).map(|()| true),
        Ok(_) => fs::remove_file(&dir).map(|()| true),
    }
}

/// What [`back_up_d27_leftovers`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Backup {
    /// There is nothing to move.
    Nothing,
    /// `<cache_dir>/responses.db` exists: the files are its sidecars.
    BesideDatabase,
    /// Copied into `dir`, then removed from the cache directory.
    Moved { dir: PathBuf, items: Vec<String> },
}

/// Moves the D27 leftovers of `cache_dir` into
/// `<data_dir>/legacy-backup/<day>/` (`<day>-1`, `-2`, … when that one is
/// taken): every one is copied and synced first, and only then are the
/// originals removed. An error before the removals leaves the originals
/// untouched and removes the partial copy.
pub(crate) fn back_up_d27_leftovers(
    cache_dir: &Path,
    data_dir: &Path,
    day: &str,
) -> Result<Backup, String> {
    if cache_dir == data_dir {
        return Ok(Backup::Nothing);
    }
    let items: Vec<&str> = D27_LEFTOVERS
        .into_iter()
        .filter(|name| fs::symlink_metadata(cache_dir.join(name)).is_ok())
        .collect();
    if items.is_empty() {
        return Ok(Backup::Nothing);
    }
    if fs::symlink_metadata(cache_dir.join(RESPONSES_DB)).is_ok() {
        return Ok(Backup::BesideDatabase);
    }
    let root = data_dir.join(BACKUP_DIR);
    fs::create_dir_all(&root).map_err(|err| format!("create {}: {err}", root.display()))?;
    let dir = create_free_dir(&root, day)?;
    let copied = items
        .iter()
        .try_for_each(|name| copy_synced(&cache_dir.join(name), &dir.join(name)))
        .and_then(|()| sync_dir(&dir))
        .and_then(|()| sync_dir(&root))
        .and_then(|()| sync_dir(data_dir));
    if let Err(err) = copied {
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("back up into {}: {err}", dir.display()));
    }
    for name in &items {
        let original = cache_dir.join(name);
        let removed = if original.is_dir() {
            fs::remove_dir_all(&original)
        } else {
            fs::remove_file(&original)
        };
        removed.map_err(|err| {
            format!(
                "copied into {}, but removing {} failed: {err}",
                dir.display(),
                original.display()
            )
        })?;
    }
    let _ = sync_dir(cache_dir);
    Ok(Backup::Moved {
        dir,
        items: items.into_iter().map(str::to_owned).collect(),
    })
}

/// Creates the first free one of `<root>/<day>`, `<root>/<day>-1`, ….
fn create_free_dir(root: &Path, day: &str) -> Result<PathBuf, String> {
    for n in 0u32..1000 {
        let name = if n == 0 {
            day.to_owned()
        } else {
            format!("{day}-{n}")
        };
        let dir = root.join(name);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(format!("create {}: {err}", dir.display())),
        }
    }
    Err(format!(
        "no free backup name for {day} in {}",
        root.display()
    ))
}

/// Copies the file or directory `from` to `to` (which must not exist) and
/// syncs every file and directory written. A symbolic link is refused.
fn copy_synced(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::other(format!(
            "{} is a symbolic link",
            from.display()
        )));
    }
    if meta.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_synced(&entry.path(), &to.join(entry.file_name()))?;
        }
        return sync_dir(to);
    }
    fs::copy(from, to)?;
    fs::File::open(to)?.sync_all()
}

/// Syncs a directory's entries to disk. Windows cannot open a directory for
/// that, and its file system journals the entries.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Runs both steps at startup and logs what they did.
pub(crate) fn clean_legacy_cache(cache_dir: &Path, data_dir: &Path) {
    match delete_seedlink_streams(cache_dir) {
        Ok(true) => log::info!(
            "cache: deleted the old INFO STREAMS cache {}",
            cache_dir.join(SEEDLINK_STREAMS_DIR).display()
        ),
        Ok(false) => {}
        Err(err) => log::warn!(
            "cache: cannot delete {}: {err}",
            cache_dir.join(SEEDLINK_STREAMS_DIR).display()
        ),
    }
    let day = chrono::Local::now().format("%Y%m%d").to_string();
    match back_up_d27_leftovers(cache_dir, data_dir, &day) {
        Ok(Backup::Nothing) => {}
        Ok(Backup::BesideDatabase) => log::info!(
            "cache: {} still has its sidecars; the responses migration reads them",
            cache_dir.join(RESPONSES_DB).display()
        ),
        Ok(Backup::Moved { dir, items }) => log::info!(
            "cache: moved {} from {} into {}",
            items.join(", "),
            cache_dir.display(),
            dir.display()
        ),
        Err(err) => log::warn!("cache: the old responses files stay where they are: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_file::tests::temp_dir;

    /// A cache directory with the D27 leftovers, and an app data directory.
    fn leftovers(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = temp_dir(tag);
        let cache = root.join("cache");
        let data = root.join("data");
        fs::create_dir_all(cache.join("responses").join("nested")).expect("cache");
        fs::create_dir_all(&data).expect("data");
        fs::write(cache.join("responses.db-wal"), b"wal frames").expect("wal");
        fs::write(cache.join("responses.db-shm"), b"shm index").expect("shm");
        fs::write(
            cache.join("responses").join("nested").join("a.xml"),
            b"<x/>",
        )
        .expect("xml");
        (root, cache, data)
    }

    fn read(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
    }

    fn assert_leftovers_in(dir: &Path) {
        assert_eq!(read(&dir.join("responses.db-wal")), b"wal frames");
        assert_eq!(read(&dir.join("responses.db-shm")), b"shm index");
        assert_eq!(read(&dir.join("responses/nested/a.xml")), b"<x/>");
    }

    #[test]
    fn deletes_the_old_streams_cache_and_nothing_else() {
        let root = temp_dir("streams");
        let cache = root.join("cache");
        let streams = cache.join(SEEDLINK_STREAMS_DIR);
        fs::create_dir_all(&streams).expect("streams");
        fs::write(streams.join("rtserve_18000.json"), "[]").expect("listing");
        fs::create_dir_all(cache.join("tt-cache")).expect("tables");
        fs::write(cache.join("tt-cache").join("NACB.tt3d"), b"table").expect("table");
        fs::write(cache.join("stations-global.tsv.gz"), b"gz").expect("catalogue");

        assert!(delete_seedlink_streams(&cache).expect("delete"));
        assert!(!streams.exists());
        assert_eq!(read(&cache.join("tt-cache/NACB.tt3d")), b"table");
        assert_eq!(read(&cache.join("stations-global.tsv.gz")), b"gz");
        assert!(!delete_seedlink_streams(&cache).expect("again"));
        // No cache directory at all.
        assert!(!delete_seedlink_streams(&root.join("none")).expect("missing"));
        let _ = fs::remove_dir_all(&root);
    }

    /// A cache directory whose entries cannot be removed keeps the streams
    /// cache, and says why.
    #[cfg(unix)]
    #[test]
    fn a_streams_cache_that_cannot_be_removed_stays() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_dir("streams-locked");
        let streams = root.join(SEEDLINK_STREAMS_DIR);
        fs::create_dir_all(&streams).expect("streams");
        fs::write(streams.join("a.json"), "[]").expect("listing");
        fs::set_permissions(&streams, fs::Permissions::from_mode(0o555)).expect("lock");
        let result = delete_seedlink_streams(&root);
        fs::set_permissions(&streams, fs::Permissions::from_mode(0o755)).expect("unlock");
        assert!(result.is_err());
        assert_eq!(read(&streams.join("a.json")), b"[]");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn moves_the_d27_leftovers_into_a_dated_backup() {
        let (root, cache, data) = leftovers("d27");
        fs::write(cache.join("stations-global.tsv.gz"), b"gz").expect("catalogue");

        let moved = back_up_d27_leftovers(&cache, &data, "20261216").expect("move");
        let dir = data.join(BACKUP_DIR).join("20261216");
        assert_eq!(
            moved,
            Backup::Moved {
                dir: dir.clone(),
                items: D27_LEFTOVERS.map(str::to_owned).to_vec(),
            }
        );
        assert_leftovers_in(&dir);
        for name in D27_LEFTOVERS {
            assert!(!cache.join(name).exists(), "{name} is still in the cache");
        }
        assert_eq!(read(&cache.join("stations-global.tsv.gz")), b"gz");

        // Once: nothing is left to move.
        assert_eq!(
            back_up_d27_leftovers(&cache, &data, "20261216"),
            Ok(Backup::Nothing)
        );
        // A WAL that shows up again the same day goes next to it.
        fs::write(cache.join("responses.db-wal"), b"later").expect("wal");
        let again = back_up_d27_leftovers(&cache, &data, "20261216").expect("again");
        let next = data.join(BACKUP_DIR).join("20261216-1");
        assert_eq!(
            again,
            Backup::Moved {
                dir: next.clone(),
                items: vec!["responses.db-wal".into()],
            }
        );
        assert_eq!(read(&next.join("responses.db-wal")), b"later");
        assert_leftovers_in(&dir);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sidecars_of_a_database_stay_for_its_migration() {
        let (root, cache, data) = leftovers("d27-db");
        fs::write(cache.join(RESPONSES_DB), b"sqlite").expect("database");
        assert_eq!(
            back_up_d27_leftovers(&cache, &data, "20261216"),
            Ok(Backup::BesideDatabase)
        );
        assert_leftovers_in(&cache);
        assert!(!data.join(BACKUP_DIR).exists());
        // The same directory for both is never cleaned.
        assert_eq!(
            back_up_d27_leftovers(&cache, &cache, "20261216"),
            Ok(Backup::Nothing)
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// A backup directory that cannot be made leaves every original.
    #[test]
    fn an_unwritable_backup_leaves_the_leftovers_in_place() {
        let (root, cache, data) = leftovers("d27-blocked");
        fs::write(data.join(BACKUP_DIR), b"a file, not a directory").expect("block");
        let err = back_up_d27_leftovers(&cache, &data, "20261216").expect_err("blocked");
        assert!(err.contains(BACKUP_DIR), "{err}");
        assert_leftovers_in(&cache);
        let _ = fs::remove_dir_all(&root);
    }

    /// A copy that fails halfway (an unreadable file under `responses/`,
    /// after the WAL was copied) removes the partial backup and leaves every
    /// original; the next start, once it can read them, moves them all.
    #[cfg(unix)]
    #[test]
    fn a_failed_copy_leaves_the_leftovers_and_no_partial_backup() {
        use std::os::unix::fs::PermissionsExt;

        let (root, cache, data) = leftovers("d27-unreadable");
        let locked = cache.join("responses/nested/a.xml");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");
        let result = back_up_d27_leftovers(&cache, &data, "20261216");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).expect("unlock");
        let err = result.expect_err("unreadable");
        assert!(err.contains("20261216"), "{err}");
        assert_leftovers_in(&cache);
        let backups: Vec<_> = fs::read_dir(data.join(BACKUP_DIR))
            .expect("backup root")
            .collect();
        assert!(backups.is_empty(), "a partial backup was kept");

        let moved = back_up_d27_leftovers(&cache, &data, "20261216").expect("retry");
        assert!(matches!(moved, Backup::Moved { .. }));
        assert_leftovers_in(&data.join(BACKUP_DIR).join("20261216"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn startup_runs_both_steps() {
        let (root, cache, data) = leftovers("startup");
        fs::create_dir_all(cache.join(SEEDLINK_STREAMS_DIR)).expect("streams");
        clean_legacy_cache(&cache, &data);
        assert!(!cache.join(SEEDLINK_STREAMS_DIR).exists());
        for name in D27_LEFTOVERS {
            assert!(!cache.join(name).exists(), "{name} is still in the cache");
        }
        let days: Vec<_> = fs::read_dir(data.join(BACKUP_DIR))
            .expect("backup root")
            .map(|entry| entry.expect("entry").path())
            .collect();
        assert_eq!(days.len(), 1);
        assert_leftovers_in(&days[0]);
        let _ = fs::remove_dir_all(&root);
    }
}
