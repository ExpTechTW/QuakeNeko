//! The one-time moves of the shell's old settings files into the store
//! (docs/STATE.md 3.4, P17): `window-state.json` into `window`, and
//! `app-prefs.json` into `general.hardware_acceleration`.
//!
//! **Crash-safe**, in the order of P15's move of `responses.db`:
//! - the old file is only read until the import has committed, so a crash
//!   or an error before then leaves it untouched, and the next start reads
//!   it again;
//! - the import and `meta.migrated.<file>` commit in one store write
//!   ([`ConfigStore::import_file`]);
//! - only then is the file renamed to `<file>.migrated` (or
//!   `<file>.migrated-<n>` when that name is taken). A crash before the
//!   rename leaves the file with the marker set: the next start renames it
//!   without importing it again, so nothing changed since is overwritten.
//!
//! Only a store on disk takes an old file. An in-memory one (the check
//! modes, or a store that would not open) would lose the values when the
//! file is renamed, so the file is left for a later start.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use qn_engine::{ConfigError, ConfigStore};

/// What [`move_into_store`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Moved {
    /// There is no old file.
    NotFound,
    /// The store is in memory: the old file is left where it is.
    InMemory,
    /// Imported into the store, then renamed to `renamed`.
    Migrated { renamed: PathBuf },
    /// Imported by an earlier start that could not rename it: renamed now,
    /// not imported again.
    Renamed { renamed: PathBuf },
}

/// Move the old file at `path` into the store once: `parse` reads its text,
/// and `import` writes the parsed value with the marker
/// (`ConfigStore::import_file` with the file name and a note). Any error
/// before the commit leaves the file untouched; an error renaming it after
/// the commit is reported too, and the next start renames it.
pub(crate) fn move_into_store<V>(
    config: &ConfigStore,
    path: &Path,
    parse: impl FnOnce(&str) -> Result<V, String>,
    import: impl FnOnce(&ConfigStore, &str, V) -> Result<bool, ConfigError>,
) -> Result<Moved, String> {
    if config.store().path().is_none() {
        return Ok(Moved::InMemory);
    }
    if !path.is_file() {
        return Ok(Moved::NotFound);
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    let earlier = config
        .store()
        .migrated(&name)
        .map_err(|err| format!("read the settings store: {err}"))?;
    if earlier.is_none() {
        let text =
            fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
        let value = parse(&text).map_err(|err| format!("{}: {err}", path.display()))?;
        import(config, &name, value).map_err(|err| format!("import {name}: {err}"))?;
    }
    let renamed = free_target(path);
    fs::rename(path, &renamed).map_err(|err| {
        format!(
            "{name} is in the settings store, but renaming {} failed: {err}",
            path.display()
        )
    })?;
    Ok(if earlier.is_none() {
        Moved::Migrated { renamed }
    } else {
        Moved::Renamed { renamed }
    })
}

/// `path` with `suffix` added to its file name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = OsString::from(path.as_os_str());
    s.push(suffix);
    PathBuf::from(s)
}

/// The first of `<file>.migrated`, `<file>.migrated-1`, … that is free.
fn free_target(path: &Path) -> PathBuf {
    let first = with_suffix(path, ".migrated");
    if !first.exists() {
        return first;
    }
    (1u32..)
        .map(|n| with_suffix(path, &format!(".migrated-{n}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Log what a move did, under `what` (`window_state`, `gpu`).
pub(crate) fn log_outcome(what: &str, path: &Path, outcome: Result<Moved, String>) {
    match outcome {
        Ok(Moved::NotFound | Moved::InMemory) => {}
        Ok(Moved::Migrated { renamed }) => log::info!(
            "{what}: moved {} into the settings store; the old file is now {}",
            path.display(),
            renamed.display()
        ),
        Ok(Moved::Renamed { renamed }) => log::info!(
            "{what}: {} was already in the settings store; renamed it to {}",
            path.display(),
            renamed.display()
        ),
        Err(err) => log::warn!("{what}: {} stays where it is: {err}", path.display()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use qn_engine::{ConfigStore, Store};

    use super::*;

    /// A fresh directory under the temp directory: tests never touch the
    /// user's real files.
    pub(crate) fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-legacy-file-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// A store on disk in `dir`.
    pub(crate) fn disk_config(dir: &Path) -> ConfigStore {
        ConfigStore::new(Store::open(dir.join(qn_engine::STORE_FILENAME)).expect("store"))
    }

    fn mark(config: &ConfigStore, name: &str, value: bool) -> Result<bool, ConfigError> {
        config.import_file::<qn_engine::config::GeneralSettings>(name, "test", |g| {
            g.run_in_background = value;
        })
    }

    #[test]
    fn a_taken_migrated_name_gets_a_number() {
        let dir = temp_dir("names");
        let config = disk_config(&dir);
        let old = dir.join("prefs.json");
        fs::write(&old, "false").expect("old file");
        fs::write(dir.join("prefs.json.migrated"), "older").expect("taken");
        let moved = move_into_store(
            &config,
            &old,
            |t| t.trim().parse::<bool>().map_err(|e| e.to_string()),
            mark,
        )
        .expect("move");
        assert_eq!(
            moved,
            Moved::Migrated {
                renamed: dir.join("prefs.json.migrated-1")
            }
        );
        assert_eq!(
            fs::read_to_string(dir.join("prefs.json.migrated")).expect("kept"),
            "older"
        );
        assert!(!config.general().expect("general").run_in_background);
        drop(config);
        let _ = fs::remove_dir_all(&dir);
    }
}
