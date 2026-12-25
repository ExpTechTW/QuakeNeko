//! Section codecs: how one settings section is exported, previewed and
//! imported (docs/SETTINGS_FORMAT.md), plus helpers for the common cases.
//!
//! - [`SectionCodec`] is the object-safe interface the archive code
//!   (`export` / `preview` / `apply`) drives, one codec per section.
//! - [`JsonDocument`] describes a section stored as one JSON document in
//!   `settings`; `qn-engine` builds its codecs on it.
//! - [`merge_by_key`] / [`merge_maps`] and the `diff_*` functions implement
//!   the keyed merge rule ("the file wins on conflicts") for list and map
//!   sections.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;

use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{SectionError, StoreError};
use crate::store::WriteTx;

/// How an incoming section is applied (docs/SETTINGS_FORMAT.md, section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    /// The section becomes the file's data.
    Overwrite,
    /// The section's keyed merge rule; the file wins on conflicts.
    Merge,
    /// The section is left as it is.
    Skip,
}

/// The problem codes of docs/SETTINGS_FORMAT.md, section 8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    // File level: nothing can be imported.
    NotGzipOrJson,
    CorruptGzip,
    InvalidJson,
    NotAnArchive,
    UnsupportedVersion,
    TooLarge,
    MissingField,
    // Section level: that section cannot be imported.
    NewerSchema,
    InvalidSection,
    InvalidValue,
    DuplicateKey,
    // Warnings: the import proceeds.
    UnknownSection,
    DroppedReference,
    AppliesOnRestart,
}

impl ProblemCode {
    /// Warnings do not block an import.
    pub fn is_warning(self) -> bool {
        matches!(
            self,
            ProblemCode::UnknownSection
                | ProblemCode::DroppedReference
                | ProblemCode::AppliesOnRestart
        )
    }
}

/// One validation problem, as the reader and the preview report it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub code: ProblemCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// JSON-path-like location inside the section's `data`, e.g. `sources[2].poll_secs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

impl Problem {
    pub fn new(code: ProblemCode, message: impl Into<String>) -> Self {
        Problem {
            code,
            section: None,
            path: None,
            message: message.into(),
        }
    }

    pub fn with_section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn at(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
}

/// Options for [`SectionCodec::export`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportOptions {
    /// Also export rows that can be downloaded again: the `responses`
    /// section's `origin: "fdsn"` epochs (docs/SETTINGS_FORMAT.md 4.14,
    /// "include downloaded responses"). Off by default.
    pub include_downloaded: bool,
}

/// Keyed counts of an import or a preview. `removed` is always 0 for `merge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportCounts {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub unchanged: usize,
}

impl ImportCounts {
    /// Nothing added, changed or removed.
    pub fn is_noop(&self) -> bool {
        self.added == 0 && self.changed == 0 && self.removed == 0
    }
}

/// What an import would change (docs/SETTINGS_FORMAT.md, section 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionDiff {
    /// Keyed sections: counts per key.
    Keyed(ImportCounts),
    /// Other sections: the top-level fields that differ, sorted.
    Fields(Vec<String>),
}

impl SectionDiff {
    /// The import would change nothing.
    pub fn is_empty(&self) -> bool {
        match self {
            SectionDiff::Keyed(c) => c.is_noop(),
            SectionDiff::Fields(f) => f.is_empty(),
        }
    }

    /// The counts of applying it. A section without keys counts as one entry.
    pub fn into_counts(self) -> ImportCounts {
        match self {
            SectionDiff::Keyed(c) => c,
            SectionDiff::Fields(f) if f.is_empty() => ImportCounts {
                unchanged: 1,
                ..ImportCounts::default()
            },
            SectionDiff::Fields(_) => ImportCounts {
                changed: 1,
                ..ImportCounts::default()
            },
        }
    }
}

/// A codec's preview of one incoming section. The archive code adds the
/// summary, size and allowed modes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionPreview {
    pub mode: ImportMode,
    pub diff: SectionDiff,
    pub problems: Vec<Problem>,
}

/// One settings section: its name, data schema, validation and import rules.
///
/// `S` is what [`SectionCodec::summary`] describes a section's data with.
/// The crate only passes it through to the preview; the app picks the type.
///
/// Object-safe, so the archive code can take `&[&dyn SectionCodec<S>]`. (The
/// sketch in docs/STATE.md uses associated consts for the name and schema;
/// those would make the trait unusable as `dyn`, so they are methods here.)
pub trait SectionCodec<S>: Send + Sync {
    /// The stable section name (docs/SETTINGS_FORMAT.md, section 4).
    fn name(&self) -> &'static str;
    /// The newest data schema this build writes.
    fn schema(&self) -> u32;
    /// Whether a plain export includes the section.
    fn default_export(&self) -> bool {
        true
    }
    /// The allowed modes; the first is the default.
    fn modes(&self) -> &'static [ImportMode];
    /// The default mode: the first of [`SectionCodec::modes`].
    fn default_mode(&self) -> ImportMode {
        self.modes().first().copied().unwrap_or(ImportMode::Skip)
    }
    /// Migrate `data` from schema `from` to [`SectionCodec::schema`]. The same
    /// function migrates stored rows and archive files.
    fn migrate(&self, from: u32, data: Value) -> Result<Value, SectionError>;
    /// Check data at the current schema.
    fn validate(&self, data: &Value) -> Result<(), Vec<Problem>>;
    /// The section's data for an archive, at the current schema, with every
    /// known field and any unknown stored field.
    fn export(&self, conn: &Connection, opts: &ExportOptions) -> Result<Value, StoreError>;
    /// What [`SectionCodec::import`] would change. `incoming` is at the current schema.
    fn preview(
        &self,
        conn: &Connection,
        incoming: &Value,
        mode: ImportMode,
    ) -> Result<SectionPreview, StoreError>;
    /// Apply `incoming` (migrated and validated) inside the archive's write.
    fn import(
        &self,
        tx: &mut WriteTx<'_>,
        incoming: Value,
        mode: ImportMode,
    ) -> Result<ImportCounts, StoreError>;
    /// What `data` holds, for the backup page. It must not fail: data that
    /// does not decode gets the codec's fallback summary.
    fn summary(&self, data: &Value) -> S;
}

/// A section stored as one JSON document in `settings`, on the section's
/// typed struct.
///
/// Unknown fields are preserved at the top level of the document: a write lays
/// the typed fields over the stored object. To keep unknown fields nested
/// inside known ones, the type itself must capture them (for example with
/// `#[serde(flatten)] extra: serde_json::Map<String, Value>`). Known fields
/// should always serialize (no `skip_serializing_if`), or a stale stored value
/// survives.
pub trait JsonDocument: Serialize + DeserializeOwned + Default + Send + Sync + 'static {
    const NAME: &'static str;
    const SCHEMA: u32;
    const DEFAULT_EXPORT: bool = true;
    /// The allowed modes; the first is the default.
    const MODES: &'static [ImportMode] = &[ImportMode::Overwrite, ImportMode::Skip];

    /// Migrate from schema `from` (older than `SCHEMA`) to `SCHEMA`.
    fn migrate(from: u32, data: Value) -> Result<Value, SectionError> {
        let _ = data;
        Err(SectionError::NoMigration {
            from,
            to: Self::SCHEMA,
        })
    }

    /// The `merge` rule; only used when `MODES` lists [`ImportMode::Merge`].
    /// The default replaces the whole document.
    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        Merged {
            counts: Self::diff(&local, &incoming).into_counts(),
            value: incoming,
        }
    }

    /// What `overwrite` would change. The default lists the top-level fields
    /// that differ; keyed sections return [`SectionDiff::Keyed`] from
    /// [`diff_by_key`] or [`diff_maps`].
    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        let local = serde_json::to_value(local).unwrap_or(Value::Null);
        let incoming = serde_json::to_value(incoming).unwrap_or(Value::Null);
        SectionDiff::Fields(field_diff(&local, &incoming))
    }
}

/// The result of a keyed merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged<T> {
    pub value: T,
    pub counts: ImportCounts,
}

/// Merge `incoming` into `local`, matching items by `key`:
/// - a match is replaced with the incoming item, in the local position;
/// - a new key is appended, in the incoming order;
/// - local items not in `incoming` are kept, in their place.
///
/// `removed` is always 0. With duplicate keys the first local item is the
/// match; validation should reject duplicates before a merge.
pub fn merge_by_key<T, K, F>(local: Vec<T>, incoming: Vec<T>, key: F) -> Merged<Vec<T>>
where
    T: PartialEq,
    K: Eq + Hash,
    F: Fn(&T) -> K,
{
    let mut out = local;
    let mut index: HashMap<K, usize> = HashMap::with_capacity(out.len() + incoming.len());
    for (i, item) in out.iter().enumerate() {
        index.entry(key(item)).or_insert(i);
    }
    let mut counts = ImportCounts::default();
    for item in incoming {
        let k = key(&item);
        match index.get(&k) {
            Some(&i) if out[i] == item => counts.unchanged += 1,
            Some(&i) => {
                out[i] = item;
                counts.changed += 1;
            }
            None => {
                index.insert(k, out.len());
                out.push(item);
                counts.added += 1;
            }
        }
    }
    Merged { value: out, counts }
}

/// Counts for replacing `local` with `incoming` (overwrite), matching by `key`.
pub fn diff_by_key<T, K, F>(local: &[T], incoming: &[T], key: F) -> ImportCounts
where
    T: PartialEq,
    K: Eq + Hash,
    F: Fn(&T) -> K,
{
    let mut by_key: HashMap<K, &T> = HashMap::with_capacity(local.len());
    for item in local {
        by_key.entry(key(item)).or_insert(item);
    }
    let mut counts = ImportCounts::default();
    let mut seen = 0;
    for item in incoming {
        match by_key.get(&key(item)) {
            Some(&old) => {
                seen += 1;
                if old == item {
                    counts.unchanged += 1;
                } else {
                    counts.changed += 1;
                }
            }
            None => counts.added += 1,
        }
    }
    counts.removed = by_key.len().saturating_sub(seen);
    counts
}

/// Merge two maps: per key the incoming value wins; local-only keys are kept.
pub fn merge_maps<K: Ord, V: PartialEq>(
    local: BTreeMap<K, V>,
    incoming: BTreeMap<K, V>,
) -> Merged<BTreeMap<K, V>> {
    let mut out = local;
    let mut counts = ImportCounts::default();
    for (k, v) in incoming {
        match out.get(&k) {
            Some(old) if *old == v => counts.unchanged += 1,
            Some(_) => {
                out.insert(k, v);
                counts.changed += 1;
            }
            None => {
                out.insert(k, v);
                counts.added += 1;
            }
        }
    }
    Merged { value: out, counts }
}

/// Counts for replacing map `local` with `incoming` (overwrite).
pub fn diff_maps<K: Ord, V: PartialEq>(
    local: &BTreeMap<K, V>,
    incoming: &BTreeMap<K, V>,
) -> ImportCounts {
    let mut counts = ImportCounts::default();
    for (k, v) in incoming {
        match local.get(k) {
            Some(old) if old == v => counts.unchanged += 1,
            Some(_) => counts.changed += 1,
            None => counts.added += 1,
        }
    }
    counts.removed = local.keys().filter(|k| !incoming.contains_key(k)).count();
    counts
}

/// The top-level fields whose values differ between two JSON objects, sorted.
/// A value that is not an object counts as an empty object.
pub fn field_diff(local: &Value, incoming: &Value) -> Vec<String> {
    let empty = Map::new();
    let a = local.as_object().unwrap_or(&empty);
    let b = incoming.as_object().unwrap_or(&empty);
    a.keys()
        .chain(b.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}
