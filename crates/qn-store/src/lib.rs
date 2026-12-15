//! The QuakeNeko settings store: one SQLite database (docs/STATE.md, section 3.3).
//!
//! - **Opening.** [`Store::open`] sets WAL and the other pragmas, migrates the
//!   table layout by `PRAGMA user_version` from `migrations/*.sql` (after a
//!   `VACUUM INTO` backup), opens a file from a newer build read-only, and
//!   renames a corrupt file before starting fresh. [`Store::in_memory`] is for
//!   check modes and tests.
//! - **Connections.** One writer behind a mutex ([`Store::write`], one
//!   transaction per call) and a pool of read-only connections ([`Store::read`]).
//! - **Changes.** [`Store::subscribe`] receives a [`StoreChange`] after every
//!   commit; a `PRAGMA data_version` watcher reports writes made by another
//!   connection or process the same way.
//! - **Sections.** One JSON document per section in `settings`.
//!   [`SectionCodec`] is the per-section import/export interface;
//!   [`JsonSection`] implements it for a [`JsonDocument`] type, and
//!   [`merge_by_key`] / [`merge_maps`] implement keyed merges.
//! - **Old files.** [`Store::write_attached`] runs one write with an old
//!   SQLite file attached, and [`WriteTx::mark_migrated`] records the
//!   one-time migration in `meta.migrated.<file>` (docs/STATE.md 3.4).
//! - **Before launch.** [`peek`] reads one section without opening a store.
//! - **Archives.** [`export`], [`read_archive`], [`preview`] and [`apply`]
//!   implement the settings file of docs/SETTINGS_FORMAT.md over any set of
//!   codecs.
//!
//! The crate knows nothing about sources, monitors or responses; the typed
//! sections live in `qn-engine`, and so does the response table's owner.

mod archive;
mod error;
mod migrate;
mod section;
mod store;

pub use archive::{
    ARCHIVE_FORMAT, ARCHIVE_VERSION, AppliedSection, ApplyError, Archive, ArchiveOptions,
    ArchivePreview, ArchiveSection, ArchiveSectionPreview, Exported, FileInfo, ImportPlan, Limits,
    MAX_COMPRESSED_BYTES, MAX_NESTING, MAX_UNCOMPRESSED_BYTES, apply, archive_file_name, export,
    format_rfc3339_utc, json_size, preview, read_archive, read_archive_from, read_archive_with,
    redact_userinfo,
};
pub use error::{SectionError, StoreError};
pub use migrate::{MIGRATIONS, Migration, backup_path, latest_version, user_version};
pub use section::{
    ExportOptions, Fallback, ImportCounts, ImportMode, JsonDocument, JsonSection, Loaded, Merged,
    Problem, ProblemCode, SectionCodec, SectionDiff, SectionPreview, diff_by_key, diff_maps,
    field_diff, merge_by_key, merge_maps,
};
pub use store::{
    BUSY_TIMEOUT, ChangeOrigin, DEFAULT_READERS, DEFAULT_WATCH_INTERVAL, MIGRATED_PREFIX,
    NewerDatabase, OpenReport, Store, StoreChange, StoreOptions, StoredSection, WriteTx,
    migrated_key, peek, read_meta, read_revision, read_section,
};
