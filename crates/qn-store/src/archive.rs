//! The settings archive: the gzip JSON container of docs/SETTINGS_FORMAT.md.
//!
//! The container is generic over [`SectionCodec`]s (and over the summary type
//! `S` they describe a section with) and knows nothing about what a section
//! holds:
//! - [`export`] writes `quakeneko-<yyyymmdd-hhmm>.json.gz` content: the
//!   envelope `{format, version, app_version, created, sections}`, pretty
//!   printed with 2-space indentation, then gzip;
//! - [`read_archive`] reads gzip or plain JSON (detected by the magic bytes),
//!   enforces the limits of section 2, and checks the envelope. File-level
//!   problems (section 8) make it fail; section envelopes that are not
//!   `{schema ≥ 1, data: object}` become `invalid_section` problems of that
//!   section only;
//! - [`preview`] migrates and validates every section with its codec and asks
//!   the codec what the default mode would change;
//! - [`apply`] imports the chosen sections in **one** store write: one failure
//!   rolls every section back.
//!
//! Compatibility (section 7): unknown top-level and envelope fields are
//! ignored, unknown sections are `unknown_section` warnings, a section with a
//! newer schema is `newer_schema` and the other sections stay importable, an
//! older schema is migrated with the codec's own `migrate`.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

use crate::error::{SectionError, StoreError};
use crate::section::{
    ExportOptions, ImportCounts, ImportMode, Problem, ProblemCode, SectionCodec, SectionDiff,
};
use crate::store::Store;

/// The `format` value of every archive.
pub const ARCHIVE_FORMAT: &str = "quakeneko-settings";
/// The container version this build reads and writes.
pub const ARCHIVE_VERSION: u32 = 1;
/// Largest file accepted, compressed or not: 256 MiB.
pub const MAX_COMPRESSED_BYTES: u64 = 256 << 20;
/// Largest JSON document accepted after decompression: 1 GiB.
pub const MAX_UNCOMPRESSED_BYTES: u64 = 1 << 30;
/// Deepest JSON nesting accepted.
pub const MAX_NESTING: usize = 64;

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The reader's limits (docs/SETTINGS_FORMAT.md, section 2). `Default` is
/// the format's; tests lower them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes read from the file, gzip or plain.
    pub compressed: u64,
    /// Bytes of JSON after decompression.
    pub uncompressed: u64,
    /// Arrays and objects inside each other.
    pub nesting: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            compressed: MAX_COMPRESSED_BYTES,
            uncompressed: MAX_UNCOMPRESSED_BYTES,
            nesting: MAX_NESTING,
        }
    }
}

/// A parsed archive whose envelope is valid. Section data is not checked
/// against any codec yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Archive {
    /// The container version (always [`ARCHIVE_VERSION`] today).
    pub version: u32,
    /// The QuakeNeko version that wrote the file. Display only.
    pub app_version: String,
    /// When the file was written, as stored (RFC 3339 UTC). Display only.
    pub created: String,
    /// Whether the file was gzip.
    pub compressed: bool,
    /// Every section in the file, sorted by name.
    pub sections: Vec<ArchiveSection>,
}

impl Archive {
    /// The section called `name`.
    pub fn section(&self, name: &str) -> Option<&ArchiveSection> {
        self.sections.iter().find(|s| s.name == name)
    }

    /// The file part of a preview.
    pub fn file_info(&self) -> FileInfo {
        FileInfo {
            version: self.version,
            app_version: self.app_version.clone(),
            created: self.created.clone(),
        }
    }
}

/// One section of an [`Archive`], as found in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveSection {
    pub name: String,
    /// The envelope's `schema`, when it is a positive integer.
    pub schema: Option<u32>,
    /// The envelope's `data` (anything, when [`ArchiveSection::problems`] says so).
    pub data: Value,
    /// Size of the envelope as compact JSON.
    pub bytes: usize,
    /// `invalid_section` when the envelope is not `{schema ≥ 1, data: object}`.
    pub problems: Vec<Problem>,
}

/// The file facts a preview shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileInfo {
    pub version: u32,
    pub app_version: String,
    pub created: String,
}

/// What importing an archive would do (docs/SETTINGS_FORMAT.md, section 9).
/// `S` is the codecs' summary type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchivePreview<S> {
    pub file: FileInfo,
    /// Problems about the file as a whole. Empty today: every section-level
    /// problem, `unknown_section` included, is listed with its section.
    pub problems: Vec<Problem>,
    /// Every section in the file, sorted by name.
    pub sections: Vec<ArchiveSectionPreview<S>>,
}

impl<S> ArchivePreview<S> {
    /// The plan the preview ticks by default: every selected section in its
    /// default mode.
    pub fn default_plan(&self) -> ImportPlan {
        self.sections
            .iter()
            .filter(|s| s.selected)
            .map(|s| (s.section.clone(), s.default_mode))
            .collect()
    }
}

/// One section of an [`ArchivePreview`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveSectionPreview<S> {
    pub section: String,
    /// A codec exists for the section.
    pub known: bool,
    /// The codec's summary of the section's data; `None` without a codec, or
    /// when the file's data is not an object.
    pub summary: Option<S>,
    /// Size of the envelope in the file.
    pub bytes: usize,
    /// The allowed modes, default first. Empty for an unknown section.
    pub modes: Vec<ImportMode>,
    pub default_mode: ImportMode,
    /// Errors disable the section; warnings do not.
    pub problems: Vec<Problem>,
    /// What the default mode would change. Empty when the section is disabled.
    pub diff: SectionDiff,
    /// Known, and no problem other than warnings.
    pub importable: bool,
    /// Ticked by default: importable and the default mode changes something.
    pub selected: bool,
}

/// Section name → mode. Sections left out, and `skip`, stay as they are.
pub type ImportPlan = BTreeMap<String, ImportMode>;

/// One section [`apply`] imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppliedSection {
    pub section: String,
    pub mode: ImportMode,
    #[serde(flatten)]
    pub counts: ImportCounts,
    /// Warnings found while validating again.
    pub problems: Vec<Problem>,
}

/// Why [`apply`] changed nothing.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The plan or a section's data is not importable. Nothing was written.
    #[error("the archive cannot be applied: {}", describe(.0))]
    Problems(Vec<Problem>),
    /// A codec or the store failed; the whole write was rolled back.
    #[error(transparent)]
    Store(#[from] StoreError),
}

fn describe(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| match &p.section {
            Some(s) => format!("{s}: {}", p.message),
            None => p.message.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// How [`export`] writes the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveOptions {
    /// Written to `app_version`, e.g. `26.1.0-26w50a`.
    pub app_version: String,
    /// The export time, Unix seconds; written to `created` in UTC.
    pub created_unix_s: i64,
    /// gzip the JSON (the format's default). `false` writes plain JSON.
    pub compress: bool,
    /// Passed to every codec's `export`.
    pub section: ExportOptions,
}

impl ArchiveOptions {
    pub fn new(app_version: impl Into<String>, created_unix_s: i64) -> Self {
        ArchiveOptions {
            app_version: app_version.into(),
            created_unix_s,
            compress: true,
            section: ExportOptions::default(),
        }
    }
}

/// The result of [`export`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported {
    /// The file content.
    pub bytes: Vec<u8>,
    /// The sections written, in codec order.
    pub sections: Vec<String>,
}

#[derive(Serialize)]
struct EnvelopeOut<'a> {
    format: &'a str,
    version: u32,
    app_version: &'a str,
    created: String,
    sections: BTreeMap<&'static str, SectionOut>,
}

#[derive(Serialize)]
struct SectionOut {
    schema: u32,
    data: Value,
}

/// Write an archive of `sections` (`None`: every codec whose
/// `default_export` is set), read from one snapshot of the store.
///
/// Each section is written at its codec's newest schema with what its
/// `export` returns. A name without a codec is refused.
pub fn export<S>(
    store: &Store,
    codecs: &[&dyn SectionCodec<S>],
    sections: Option<&[&str]>,
    opts: &ArchiveOptions,
) -> Result<Exported, StoreError> {
    if let Some(names) = sections {
        for name in names {
            if !codecs.iter().any(|c| c.name() == *name) {
                return Err(StoreError::Section {
                    section: (*name).to_owned(),
                    source: SectionError::Invalid("no codec for this section".to_owned()),
                });
            }
        }
    }
    let chosen: Vec<&dyn SectionCodec<S>> = codecs
        .iter()
        .copied()
        .filter(|c| match sections {
            Some(names) => names.contains(&c.name()),
            None => c.default_export(),
        })
        .collect();
    let out = store.read(|conn| {
        // One read transaction: every section comes from the same commit.
        let snapshot = conn.unchecked_transaction()?;
        let mut out = BTreeMap::new();
        for codec in &chosen {
            let data = codec.export(&snapshot, &opts.section)?;
            if !data.is_object() {
                return Err(StoreError::NotAnObject {
                    section: codec.name().to_owned(),
                });
            }
            out.insert(
                codec.name(),
                SectionOut {
                    schema: codec.schema(),
                    data,
                },
            );
        }
        Ok::<_, StoreError>(out)
    })?;
    let envelope = EnvelopeOut {
        format: ARCHIVE_FORMAT,
        version: ARCHIVE_VERSION,
        app_version: &opts.app_version,
        created: format_rfc3339_utc(opts.created_unix_s),
        sections: out,
    };
    let mut json = serde_json::to_vec_pretty(&envelope)?;
    json.push(b'\n');
    let bytes = if opts.compress {
        // flate2 writes no file name and a zero mtime: no machine identity.
        let mut gz = GzEncoder::new(Vec::with_capacity(json.len() / 4), Compression::default());
        gz.write_all(&json)
            .map_err(|e| StoreError::io("gzip the archive", e))?;
        gz.finish()
            .map_err(|e| StoreError::io("gzip the archive", e))?
    } else {
        json
    };
    Ok(Exported {
        bytes,
        sections: chosen.iter().map(|c| c.name().to_owned()).collect(),
    })
}

/// Read an archive from memory with the format's limits.
pub fn read_archive(bytes: &[u8]) -> Result<Archive, Vec<Problem>> {
    read_archive_from(bytes, &Limits::default())
}

/// [`read_archive`] with explicit limits.
pub fn read_archive_with(bytes: &[u8], limits: &Limits) -> Result<Archive, Vec<Problem>> {
    read_archive_from(bytes, limits)
}

/// Read an archive from `reader`. At most `limits.compressed + 1` bytes are
/// read: a longer input fails with `too_large` and is not read further. A
/// read error is reported as `not_gzip_or_json`.
pub fn read_archive_from<R: Read>(reader: R, limits: &Limits) -> Result<Archive, Vec<Problem>> {
    let mut raw = Vec::new();
    reader
        .take(limits.compressed.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| {
            file_problem(
                ProblemCode::NotGzipOrJson,
                format!("the file cannot be read: {e}"),
            )
        })?;
    if raw.len() as u64 > limits.compressed {
        return Err(file_problem(
            ProblemCode::TooLarge,
            format!("the file is larger than {} bytes", limits.compressed),
        ));
    }
    let compressed = raw.starts_with(&GZIP_MAGIC);
    let text = if compressed {
        let mut out = Vec::new();
        GzDecoder::new(raw.as_slice())
            .take(limits.uncompressed.saturating_add(1))
            .read_to_end(&mut out)
            .map_err(|e| {
                file_problem(
                    ProblemCode::CorruptGzip,
                    format!("the gzip stream is broken: {e}"),
                )
            })?;
        if out.len() as u64 > limits.uncompressed {
            return Err(file_problem(
                ProblemCode::TooLarge,
                format!(
                    "the content is larger than {} bytes uncompressed",
                    limits.uncompressed
                ),
            ));
        }
        out
    } else {
        if raw.len() as u64 > limits.uncompressed {
            return Err(file_problem(
                ProblemCode::TooLarge,
                format!("the content is larger than {} bytes", limits.uncompressed),
            ));
        }
        raw
    };
    let body = text.strip_prefix(UTF8_BOM).unwrap_or(&text);
    let json_like = matches!(
        body.iter().find(|b| !b.is_ascii_whitespace()),
        Some(b'{' | b'[')
    );
    if !compressed && !json_like {
        return Err(file_problem(
            ProblemCode::NotGzipOrJson,
            "the file is neither gzip nor JSON",
        ));
    }
    if nesting_exceeds(body, limits.nesting) {
        return Err(file_problem(
            ProblemCode::TooLarge,
            format!("the JSON is nested deeper than {} levels", limits.nesting),
        ));
    }
    let value: Value = serde_json::from_slice(body).map_err(|e| {
        file_problem(
            ProblemCode::InvalidJson,
            format!("line {}, column {}: {e}", e.line(), e.column()),
        )
    })?;
    parse_envelope(value, compressed)
}

fn file_problem(code: ProblemCode, message: impl Into<String>) -> Vec<Problem> {
    vec![Problem::new(code, message)]
}

/// True when arrays and objects nest deeper than `max`. Brackets inside
/// strings do not count.
fn nesting_exceeds(json: &[u8], max: usize) -> bool {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &b in json {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

fn parse_envelope(value: Value, compressed: bool) -> Result<Archive, Vec<Problem>> {
    let Value::Object(top) = value else {
        return Err(file_problem(
            ProblemCode::NotAnArchive,
            "the JSON is not an object, so it is not a settings archive",
        ));
    };
    match top.get("format") {
        Some(Value::String(f)) if f == ARCHIVE_FORMAT => {}
        Some(other) => {
            return Err(file_problem(
                ProblemCode::NotAnArchive,
                format!("format is {other}, not \"{ARCHIVE_FORMAT}\""),
            ));
        }
        None => {
            return Err(file_problem(
                ProblemCode::NotAnArchive,
                format!("format is missing; a settings archive has \"{ARCHIVE_FORMAT}\""),
            ));
        }
    }
    let version = match top.get("version") {
        None => {
            return Err(vec![
                Problem::new(ProblemCode::MissingField, "version is missing").at("version"),
            ]);
        }
        Some(v) => match v.as_u64() {
            Some(n) if n == u64::from(ARCHIVE_VERSION) => ARCHIVE_VERSION,
            _ => {
                return Err(vec![
                    Problem::new(
                        ProblemCode::UnsupportedVersion,
                        format!(
                            "container version {v} is not supported; this build reads \
                             version {ARCHIVE_VERSION}"
                        ),
                    )
                    .at("version"),
                ]);
            }
        },
    };
    let mut problems = Vec::new();
    let mut string_field = |key: &str| match top.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => {
            problems.push(
                Problem::new(
                    ProblemCode::MissingField,
                    format!("{key} must be a string, got {other}"),
                )
                .at(key),
            );
            None
        }
        None => {
            problems
                .push(Problem::new(ProblemCode::MissingField, format!("{key} is missing")).at(key));
            None
        }
    };
    let app_version = string_field("app_version");
    let created = string_field("created");
    let sections = match top.get("sections") {
        Some(Value::Object(m)) => Some(m),
        Some(other) => {
            problems.push(
                Problem::new(
                    ProblemCode::MissingField,
                    format!("sections must be an object, got {}", kind_of(other)),
                )
                .at("sections"),
            );
            None
        }
        None => {
            problems.push(
                Problem::new(ProblemCode::MissingField, "sections is missing").at("sections"),
            );
            None
        }
    };
    let (Some(app_version), Some(created), Some(sections)) = (app_version, created, sections)
    else {
        return Err(problems);
    };
    Ok(Archive {
        version,
        app_version,
        created,
        compressed,
        sections: sections
            .iter()
            .map(|(name, env)| parse_section(name, env))
            .collect(),
    })
}

fn parse_section(name: &str, env: &Value) -> ArchiveSection {
    let bytes = serde_json::to_vec(env).map_or(0, |v| v.len());
    let invalid =
        |message: String| Problem::new(ProblemCode::InvalidSection, message).with_section(name);
    let Value::Object(env) = env else {
        return ArchiveSection {
            name: name.to_owned(),
            schema: None,
            data: Value::Null,
            bytes,
            problems: vec![invalid(format!(
                "the section envelope must be an object, got {}",
                kind_of(env)
            ))],
        };
    };
    let mut problems = Vec::new();
    let schema = env
        .get("schema")
        .and_then(Value::as_u64)
        .filter(|&s| s >= 1)
        .and_then(|s| u32::try_from(s).ok());
    if schema.is_none() {
        let found = env
            .get("schema")
            .map_or("nothing".to_owned(), Value::to_string);
        problems
            .push(invalid(format!("schema must be a positive integer, got {found}")).at("schema"));
    }
    let data = env.get("data").cloned().unwrap_or(Value::Null);
    if !data.is_object() {
        problems
            .push(invalid(format!("data must be an object, got {}", kind_of(&data))).at("data"));
    }
    ArchiveSection {
        name: name.to_owned(),
        schema,
        data,
        bytes,
        problems,
    }
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// Migrate and validate one section with its codec. `Ok` carries the data at
/// the codec's schema plus any warnings; `Err` carries at least one error.
fn prepare<S>(
    codec: &dyn SectionCodec<S>,
    section: &ArchiveSection,
) -> Result<(Value, Vec<Problem>), Vec<Problem>> {
    let name = codec.name();
    if !section.problems.is_empty() {
        return Err(section.problems.clone());
    }
    let Some(schema) = section.schema else {
        return Err(vec![
            Problem::new(ProblemCode::InvalidSection, "schema is missing").with_section(name),
        ]);
    };
    if schema > codec.schema() {
        return Err(vec![newer_schema(name, schema, codec.schema())]);
    }
    let data = codec
        .migrate(schema, section.data.clone())
        .map_err(|e| match e {
            SectionError::NewerSchema { found, known } => vec![newer_schema(name, found, known)],
            other => vec![
                Problem::new(
                    ProblemCode::InvalidSection,
                    format!("cannot migrate from schema {schema}: {other}"),
                )
                .with_section(name),
            ],
        })?;
    if !data.is_object() {
        return Err(vec![
            Problem::new(ProblemCode::InvalidSection, "data must be an object").with_section(name),
        ]);
    }
    match codec.validate(&data) {
        Ok(()) => Ok((data, Vec::new())),
        Err(problems) => {
            let problems = with_section(problems, name);
            if problems.iter().all(|p| p.code.is_warning()) {
                Ok((data, problems))
            } else {
                Err(problems)
            }
        }
    }
}

fn newer_schema(name: &str, found: u32, known: u32) -> Problem {
    Problem::new(
        ProblemCode::NewerSchema,
        format!("written by a newer QuakeNeko (schema {found}; this build knows up to {known})"),
    )
    .with_section(name)
}

fn with_section(problems: Vec<Problem>, name: &str) -> Vec<Problem> {
    problems
        .into_iter()
        .map(|mut p| {
            p.section.get_or_insert_with(|| name.to_owned());
            p
        })
        .collect()
}

fn push_unique(into: &mut Vec<Problem>, more: Vec<Problem>) {
    for p in more {
        if !into.contains(&p) {
            into.push(p);
        }
    }
}

fn blocking(problems: &[Problem]) -> bool {
    problems.iter().any(|p| !p.code.is_warning())
}

/// Preview every section of `archive` against one snapshot of the store.
pub fn preview<S>(
    store: &Store,
    codecs: &[&dyn SectionCodec<S>],
    archive: &Archive,
) -> Result<ArchivePreview<S>, StoreError> {
    let sections = store.read(|conn| {
        let snapshot = conn.unchecked_transaction()?;
        archive
            .sections
            .iter()
            .map(|section| preview_section(&snapshot, codecs, section))
            .collect::<Result<Vec<_>, StoreError>>()
    })?;
    Ok(ArchivePreview {
        file: archive.file_info(),
        problems: Vec::new(),
        sections,
    })
}

fn preview_section<S>(
    conn: &Connection,
    codecs: &[&dyn SectionCodec<S>],
    section: &ArchiveSection,
) -> Result<ArchiveSectionPreview<S>, StoreError> {
    let Some(codec) = codecs.iter().copied().find(|c| c.name() == section.name) else {
        return Ok(ArchiveSectionPreview {
            section: section.name.clone(),
            known: false,
            summary: None,
            bytes: section.bytes,
            modes: Vec::new(),
            default_mode: ImportMode::Skip,
            problems: vec![
                Problem::new(
                    ProblemCode::UnknownSection,
                    "this version of QuakeNeko does not know this section; it is ignored",
                )
                .with_section(&section.name),
            ],
            diff: SectionDiff::Fields(Vec::new()),
            importable: false,
            selected: false,
        });
    };
    let mode = codec.default_mode();
    let (summary, problems, diff) = match prepare(codec, section) {
        Ok((data, mut problems)) => {
            let p = codec.preview(conn, &data, mode)?;
            push_unique(&mut problems, with_section(p.problems, codec.name()));
            let diff = if blocking(&problems) {
                SectionDiff::Fields(Vec::new())
            } else {
                p.diff
            };
            (Some(codec.summary(&data)), problems, diff)
        }
        // The file's data as it is; the codec falls back on what it cannot read.
        Err(problems) => (
            section
                .data
                .is_object()
                .then(|| codec.summary(&section.data)),
            problems,
            SectionDiff::Fields(Vec::new()),
        ),
    };
    let importable = !blocking(&problems);
    Ok(ArchiveSectionPreview {
        section: section.name.clone(),
        known: true,
        summary,
        bytes: section.bytes,
        modes: codec.modes().to_vec(),
        default_mode: mode,
        selected: importable && mode != ImportMode::Skip && !diff.is_empty(),
        importable,
        problems,
        diff,
    })
}

/// Import the sections of `plan` in one store write, in codec order (so a
/// section may depend on one imported before it). Each section is migrated
/// and validated again inside the transaction. Any problem, or any codec
/// error, rolls the whole write back and nothing changes. A plan with only
/// `skip` writes nothing.
pub fn apply<S>(
    store: &Store,
    codecs: &[&dyn SectionCodec<S>],
    archive: &Archive,
    plan: &ImportPlan,
) -> Result<Vec<AppliedSection>, ApplyError> {
    let mut problems = Vec::new();
    for (name, mode) in plan {
        let Some(codec) = codecs.iter().find(|c| c.name() == name) else {
            problems.push(
                Problem::new(ProblemCode::UnknownSection, "no codec for this section")
                    .with_section(name),
            );
            continue;
        };
        if *mode == ImportMode::Skip {
            continue;
        }
        if archive.section(name).is_none() {
            problems.push(
                Problem::new(
                    ProblemCode::InvalidSection,
                    "the section is not in the file",
                )
                .with_section(name),
            );
        } else if !codec.modes().contains(mode) {
            problems.push(
                Problem::new(
                    ProblemCode::InvalidSection,
                    format!("import mode {} is not allowed", mode_name(*mode)),
                )
                .with_section(name),
            );
        }
    }
    if !problems.is_empty() {
        return Err(ApplyError::Problems(problems));
    }
    let chosen: Vec<(&dyn SectionCodec<S>, ImportMode, &ArchiveSection)> = codecs
        .iter()
        .copied()
        .filter_map(|codec| {
            let mode = *plan.get(codec.name())?;
            let section = archive.section(codec.name())?;
            (mode != ImportMode::Skip).then_some((codec, mode, section))
        })
        .collect();
    if chosen.is_empty() {
        return Ok(Vec::new());
    }
    store.write(|tx| {
        let mut applied = Vec::with_capacity(chosen.len());
        for (codec, mode, section) in &chosen {
            let (data, warnings) = prepare(*codec, section).map_err(ApplyError::Problems)?;
            let counts = codec.import(tx, data, *mode)?;
            applied.push(AppliedSection {
                section: codec.name().to_owned(),
                mode: *mode,
                counts,
                problems: warnings,
            });
        }
        Ok(applied)
    })
}

fn mode_name(mode: ImportMode) -> &'static str {
    match mode {
        ImportMode::Overwrite => "overwrite",
        ImportMode::Merge => "merge",
        ImportMode::Skip => "skip",
    }
}

/// `url` without its userinfo, or `None` when it has none
/// (docs/SETTINGS_FORMAT.md, section 6). Handles `scheme://user:pass@host/…`
/// and a bare `user@host:port`.
///
/// ```
/// use qn_store::redact_userinfo;
/// assert_eq!(redact_userinfo("https://user:pass@host/").as_deref(), Some("https://host/"));
/// assert_eq!(redact_userinfo("https://host/"), None);
/// ```
pub fn redact_userinfo(url: &str) -> Option<String> {
    let (prefix, rest) = match url.find("://") {
        Some(i) if is_scheme(&url[..i]) => url.split_at(i + 3),
        _ => ("", url),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let at = rest[..end].rfind('@')?;
    Some(format!("{prefix}{}", &rest[at + 1..]))
}

fn is_scheme(s: &str) -> bool {
    let s = s.trim_start();
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The conventional file name, `quakeneko-YYYYMMDD-HHMM.json.gz`, for an
/// export at `epoch_s` (Unix seconds) shown in a timezone `utc_offset_s`
/// seconds east of UTC (Taipei: 28 800).
pub fn archive_file_name(epoch_s: f64, utc_offset_s: i32) -> String {
    let secs = if epoch_s.is_finite() {
        epoch_s.floor() as i64
    } else {
        0
    };
    let (y, mo, d, h, mi, _) = civil(secs + i64::from(utc_offset_s));
    format!("quakeneko-{y:04}{mo:02}{d:02}-{h:02}{mi:02}.json.gz")
}

/// `YYYY-MM-DDTHH:MM:SSZ` for Unix seconds.
pub fn format_rfc3339_utc(unix_s: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix_s);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Proleptic Gregorian date and time of Unix seconds (H. Hinnant's algorithm).
fn civil(unix_s: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = unix_s.div_euclid(86_400);
    let tod = unix_s.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        (tod / 3_600) as u32,
        (tod % 3_600 / 60) as u32,
        (tod % 60) as u32,
    )
}

/// Size of a section's data as compact JSON, for inventories.
pub fn json_size(data: &Value) -> usize {
    serde_json::to_vec(data).map_or(0, |v| v.len())
}
