//! Section codecs: how one settings section is exported, previewed and
//! imported (docs/SETTINGS_FORMAT.md), plus helpers for the common cases.
//!
//! - [`SectionCodec`] is the object-safe interface the archive code
//!   (`export` / `preview` / `apply`) drives, one codec per section.
//! - [`JsonSection`] implements it for a section stored as one JSON document
//!   in `settings`, described by a [`JsonDocument`] type.
//! - [`merge_by_key`] / [`merge_maps`] and the `diff_*` functions implement
//!   the keyed merge rule ("the file wins on conflicts") for list and map
//!   sections.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;

use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{SectionError, StoreError};
use crate::store::{WriteTx, read_section};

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

    fn into_counts(self) -> ImportCounts {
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
/// The crate only passes it through to the preview; the app picks the type
/// (structured data its pages translate, or [`JsonSection`]'s plain text).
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

/// A section stored as one JSON document in `settings`. Implement it on the
/// section's typed struct and use [`JsonSection<T>`] as the codec.
///
/// Unknown fields are preserved at the top level of the document: writes lay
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

    /// Field rules beyond what deserializing checks.
    fn check(&self) -> Result<(), Vec<Problem>> {
        Ok(())
    }

    /// The `merge` rule; only used when `MODES` lists [`ImportMode::Merge`].
    /// The default replaces the whole document.
    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let same = serde_json::to_value(&local).ok() == serde_json::to_value(&incoming).ok();
        let counts = if same {
            ImportCounts {
                unchanged: 1,
                ..ImportCounts::default()
            }
        } else {
            ImportCounts {
                changed: 1,
                ..ImportCounts::default()
            }
        };
        Merged {
            value: incoming,
            counts,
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

    /// The plain-text summary [`JsonSection`] reports, e.g. "step 45 s".
    fn summary(&self) -> String {
        Self::NAME.to_owned()
    }
}

/// The section as stored, interpreted for this build.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded<T> {
    /// The stored value, or the default when [`Loaded::fallback`] is set or
    /// the section was never written.
    pub value: T,
    /// `settings.revision` of the row, `None` when there is no row.
    pub revision: Option<u64>,
    /// Why the stored data was not used.
    pub fallback: Option<Fallback>,
}

impl<T> Loaded<T> {
    /// The stored section comes from a newer build: show defaults, disable its
    /// controls, never write it.
    pub fn read_only(&self) -> bool {
        matches!(self.fallback, Some(Fallback::NewerSchema { .. }))
    }
}

/// Why [`Loaded::value`] is the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fallback {
    /// Written by a newer QuakeNeko; the stored JSON is kept untouched.
    NewerSchema { found: u32 },
    /// The stored data did not migrate or deserialize; the next save repairs it.
    Invalid(String),
}

/// The [`SectionCodec`] of a [`JsonDocument`], plus typed `load` / `save`.
pub struct JsonSection<T>(PhantomData<fn() -> T>);

impl<T> JsonSection<T> {
    pub const fn new() -> Self {
        JsonSection(PhantomData)
    }
}

impl<T> Default for JsonSection<T> {
    fn default() -> Self {
        JsonSection::new()
    }
}

impl<T> Clone for JsonSection<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for JsonSection<T> {}

impl<T: JsonDocument> fmt::Debug for JsonSection<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JsonSection({})", T::NAME)
    }
}

/// The stored row of a section, ready for this build.
struct Current<T> {
    /// The stored object (migrated), the base that keeps unknown fields.
    raw: Map<String, Value>,
    value: T,
    revision: Option<u64>,
    fallback: Option<Fallback>,
}

impl<T: JsonDocument> JsonSection<T> {
    /// Read the section. Never fails on bad data: a newer schema or data that
    /// does not migrate or deserialize gives the default with a [`Fallback`].
    pub fn load(&self, conn: &Connection) -> Result<Loaded<T>, StoreError> {
        let c = self.current(conn)?;
        Ok(Loaded {
            value: c.value,
            revision: c.revision,
            fallback: c.fallback,
        })
    }

    /// Write `value` over the stored document, keeping its unknown top-level
    /// fields. Refused when the stored section has a newer schema.
    pub fn save(&self, tx: &mut WriteTx<'_>, value: &T) -> Result<(), StoreError> {
        let c = self.writable(tx)?;
        let data = overlay(c.raw, value)?;
        tx.put_section(T::NAME, T::SCHEMA, &Value::Object(data))
    }

    /// Deserialize data at the current schema.
    pub fn decode(&self, data: &Value) -> Result<T, StoreError> {
        serde_json::from_value(data.clone())
            .map_err(|e| StoreError::section(T::NAME, SectionError::Json(e)))
    }

    fn current(&self, conn: &Connection) -> Result<Current<T>, StoreError> {
        let Some(row) = read_section(conn, T::NAME)? else {
            return Ok(Current {
                raw: Map::new(),
                value: T::default(),
                revision: None,
                fallback: None,
            });
        };
        let revision = Some(row.revision);
        let fallback_to = |raw: Map<String, Value>, fallback: Fallback| Current {
            raw,
            value: T::default(),
            revision,
            fallback: Some(fallback),
        };
        if row.schema > T::SCHEMA {
            return Ok(fallback_to(
                into_object(row.data),
                Fallback::NewerSchema { found: row.schema },
            ));
        }
        let data = if row.schema < T::SCHEMA {
            match T::migrate(row.schema, row.data) {
                Ok(data) => data,
                Err(e) => return Ok(fallback_to(Map::new(), Fallback::Invalid(e.to_string()))),
            }
        } else {
            row.data
        };
        match serde_json::from_value::<T>(data.clone()) {
            Ok(value) => Ok(Current {
                raw: into_object(data),
                value,
                revision,
                fallback: None,
            }),
            Err(e) => Ok(fallback_to(
                into_object(data),
                Fallback::Invalid(e.to_string()),
            )),
        }
    }

    /// [`JsonSection::current`], refusing a newer stored schema.
    fn writable(&self, conn: &Connection) -> Result<Current<T>, StoreError> {
        let c = self.current(conn)?;
        if let Some(Fallback::NewerSchema { found }) = c.fallback {
            return Err(StoreError::section(
                T::NAME,
                SectionError::NewerSchema {
                    found,
                    known: T::SCHEMA,
                },
            ));
        }
        Ok(c)
    }

    fn check_mode(&self, mode: ImportMode) -> Result<(), StoreError> {
        if mode == ImportMode::Skip || T::MODES.contains(&mode) {
            Ok(())
        } else {
            Err(StoreError::section(
                T::NAME,
                SectionError::Invalid(format!("import mode {mode:?} is not allowed")),
            ))
        }
    }
}

impl<T: JsonDocument> SectionCodec<String> for JsonSection<T> {
    fn name(&self) -> &'static str {
        T::NAME
    }

    fn schema(&self) -> u32 {
        T::SCHEMA
    }

    fn default_export(&self) -> bool {
        T::DEFAULT_EXPORT
    }

    fn modes(&self) -> &'static [ImportMode] {
        T::MODES
    }

    fn migrate(&self, from: u32, data: Value) -> Result<Value, SectionError> {
        match from.cmp(&T::SCHEMA) {
            std::cmp::Ordering::Equal => Ok(data),
            std::cmp::Ordering::Less => T::migrate(from, data),
            std::cmp::Ordering::Greater => Err(SectionError::NewerSchema {
                found: from,
                known: T::SCHEMA,
            }),
        }
    }

    fn validate(&self, data: &Value) -> Result<(), Vec<Problem>> {
        if !data.is_object() {
            return Err(vec![
                Problem::new(ProblemCode::InvalidSection, "data must be an object")
                    .with_section(T::NAME),
            ]);
        }
        let value: T = serde_json::from_value(data.clone()).map_err(|e| {
            vec![Problem::new(ProblemCode::InvalidValue, e.to_string()).with_section(T::NAME)]
        })?;
        value.check().map_err(|problems| {
            problems
                .into_iter()
                .map(|mut p| {
                    p.section.get_or_insert_with(|| T::NAME.to_owned());
                    p
                })
                .collect()
        })
    }

    fn export(&self, conn: &Connection, _opts: &ExportOptions) -> Result<Value, StoreError> {
        let c = self.writable(conn)?;
        Ok(Value::Object(overlay(c.raw, &c.value)?))
    }

    fn preview(
        &self,
        conn: &Connection,
        incoming: &Value,
        mode: ImportMode,
    ) -> Result<SectionPreview, StoreError> {
        let mut problems = self.validate(incoming).err().unwrap_or_default();
        if self.check_mode(mode).is_err() {
            problems.push(
                Problem::new(
                    ProblemCode::InvalidSection,
                    format!("import mode {mode:?} is not allowed"),
                )
                .with_section(T::NAME),
            );
        }
        let current = self.current(conn)?;
        if current.read_only() {
            problems.push(
                Problem::new(
                    ProblemCode::NewerSchema,
                    "the stored section was written by a newer QuakeNeko",
                )
                .with_section(T::NAME),
            );
        }
        let blocked = problems.iter().any(|p| !p.code.is_warning());
        let diff = if blocked || mode == ImportMode::Skip {
            SectionDiff::Fields(Vec::new())
        } else {
            let incoming = self.decode(incoming)?;
            match mode {
                ImportMode::Merge => SectionDiff::Keyed(T::merge(current.value, incoming).counts),
                _ => T::diff(&current.value, &incoming),
            }
        };
        Ok(SectionPreview {
            mode,
            diff,
            problems,
        })
    }

    fn import(
        &self,
        tx: &mut WriteTx<'_>,
        incoming: Value,
        mode: ImportMode,
    ) -> Result<ImportCounts, StoreError> {
        self.check_mode(mode)?;
        if mode == ImportMode::Skip {
            return Ok(ImportCounts::default());
        }
        let current = self.writable(tx)?;
        let typed = self.decode(&incoming)?;
        let Value::Object(incoming_raw) = incoming else {
            return Err(StoreError::NotAnObject {
                section: T::NAME.to_owned(),
            });
        };
        let (data, counts) = match mode {
            ImportMode::Merge => {
                // Unknown fields: the file's win, local ones are kept.
                let mut base = current.raw;
                base.extend(incoming_raw);
                let merged = T::merge(current.value, typed);
                (overlay(base, &merged.value)?, merged.counts)
            }
            _ => {
                let counts = T::diff(&current.value, &typed).into_counts();
                (overlay(incoming_raw, &typed)?, counts)
            }
        };
        tx.put_section(T::NAME, T::SCHEMA, &Value::Object(data))?;
        Ok(counts)
    }

    fn summary(&self, data: &Value) -> String {
        serde_json::from_value::<T>(data.clone())
            .map(|v| v.summary())
            .unwrap_or_else(|_| T::NAME.to_owned())
    }
}

impl<T> Current<T> {
    fn read_only(&self) -> bool {
        matches!(self.fallback, Some(Fallback::NewerSchema { .. }))
    }
}

/// `base` with the serialized fields of `value` laid over it.
fn overlay<T: JsonDocument>(
    mut base: Map<String, Value>,
    value: &T,
) -> Result<Map<String, Value>, StoreError> {
    match serde_json::to_value(value)? {
        Value::Object(known) => {
            base.extend(known);
            Ok(base)
        }
        _ => Err(StoreError::NotAnObject {
            section: T::NAME.to_owned(),
        }),
    }
}

fn into_object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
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
