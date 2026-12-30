//! Error types of the store and of section codecs.

use std::io;
use std::path::PathBuf;

use rusqlite::ffi::ErrorCode;

/// Everything that can go wrong while opening, reading or writing the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    /// A table-layout migration failed; its transaction was rolled back.
    #[error("migration {version} failed: {source}")]
    Migration {
        version: u32,
        #[source]
        source: rusqlite::Error,
    },

    /// A pre-migration backup failed validation (integrity, version or
    /// schema). The backup was discarded and the migration did not run.
    #[error("backup validation failed: {0}")]
    Backup(String),

    /// The migration list is not `1, 2, 3, …` (a programming error).
    #[error("bad migration list: {0}")]
    BadMigrations(String),

    /// The file was written by a newer build: it is open read-only and every
    /// write is refused.
    #[error(
        "the database was written by a newer QuakeNeko (layout {found}, this build knows up to \
         {known}); it is open read-only"
    )]
    ReadOnly { found: u32, known: u32 },

    #[error("section {section}: {source}")]
    Section {
        section: String,
        #[source]
        source: SectionError,
    },

    /// Section data must always be a JSON object (docs/SETTINGS_FORMAT.md, section 3).
    #[error("section {section}: data must be a JSON object")]
    NotAnObject { section: String },

    /// `meta.revision` is maintained by [`crate::Store::write`] only.
    #[error("meta key {0:?} is managed by the store")]
    ReservedMetaKey(String),

    #[error("path is not valid UTF-8: {}", .0.display())]
    InvalidPath(PathBuf),
}

impl StoreError {
    pub(crate) fn io(context: impl Into<String>, source: io::Error) -> Self {
        StoreError::Io {
            context: context.into(),
            source,
        }
    }

    /// The SQLite primary error code, when this error came from SQLite.
    pub fn sqlite_code(&self) -> Option<ErrorCode> {
        match self {
            StoreError::Sqlite(e) | StoreError::Migration { source: e, .. } => {
                e.sqlite_error_code()
            }
            _ => None,
        }
    }

    /// `SQLITE_CORRUPT` or `SQLITE_NOTADB`: the file is damaged or is not a database.
    pub fn is_corrupt(&self) -> bool {
        matches!(
            self.sqlite_code(),
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
        )
    }
}

/// Errors of one section's data, independent of the database.
#[derive(Debug, thiserror::Error)]
pub enum SectionError {
    /// The data was written by a newer QuakeNeko; it is kept untouched.
    #[error("schema {found} is newer than this build knows ({known})")]
    NewerSchema { found: u32, known: u32 },

    #[error("no migration from schema {from} to {to}")]
    NoMigration { from: u32, to: u32 },

    #[error("{0}")]
    Invalid(String),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}
