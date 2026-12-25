//! The settings archive container (docs/SETTINGS_FORMAT.md): reading,
//! limits, file- and section-level problems, preview, atomic apply, export
//! round trips, URL redaction and the file name. The codecs here are test
//! codecs; the real ones live in `qn-engine` (`config.rs`).

use std::io::{self, Read, Write};
use std::marker::PhantomData;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use qn_store::{
    ARCHIVE_FORMAT, ApplyError, ArchiveOptions, ImportCounts, ImportMode, ImportPlan, JsonDocument,
    Limits, Merged, Problem, ProblemCode, SectionCodec, SectionDiff, SectionError, SectionPreview,
    Store, StoreError, WriteTx, apply, archive_file_name, diff_by_key, export, format_rfc3339_utc,
    merge_by_key, preview, read_archive, read_archive_from, read_archive_with, read_section,
    redact_userinfo,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

// ------------------------------------------------------------ test codecs

/// What the test codec needs besides the document itself.
trait TestDocument: JsonDocument {
    fn check(&self) -> Vec<Problem> {
        Vec::new()
    }

    fn summary(&self) -> String {
        Self::NAME.to_owned()
    }
}

/// The plainest codec of a [`JsonDocument`]; unknown fields are kept.
struct TestSection<T>(PhantomData<fn() -> T>);

impl<T: TestDocument> TestSection<T> {
    /// The stored object, or an empty one, and its value.
    fn local(&self, conn: &Connection) -> Result<(Map<String, Value>, T), StoreError> {
        let Some(row) = read_section(conn, T::NAME)? else {
            return Ok((Map::new(), T::default()));
        };
        let value = serde_json::from_value(row.data.clone())?;
        Ok((serde_json::from_value(row.data)?, value))
    }
}

impl<T: TestDocument> SectionCodec<String> for TestSection<T> {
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
        if from == T::SCHEMA {
            Ok(data)
        } else {
            T::migrate(from, data)
        }
    }
    fn validate(&self, data: &Value) -> Result<(), Vec<Problem>> {
        let problems = match serde_json::from_value::<T>(data.clone()) {
            _ if !data.is_object() => {
                vec![Problem::new(
                    ProblemCode::InvalidSection,
                    "data must be an object",
                )]
            }
            Ok(value) => value.check(),
            Err(e) => vec![Problem::new(ProblemCode::InvalidValue, e.to_string())],
        };
        if problems.is_empty() {
            return Ok(());
        }
        Err(problems
            .into_iter()
            .map(|p| p.with_section(T::NAME))
            .collect())
    }
    fn export(
        &self,
        conn: &Connection,
        _opts: &qn_store::ExportOptions,
    ) -> Result<Value, StoreError> {
        let (raw, value) = self.local(conn)?;
        overlay(raw, &value)
    }
    fn preview(
        &self,
        conn: &Connection,
        incoming: &Value,
        mode: ImportMode,
    ) -> Result<SectionPreview, StoreError> {
        let problems = self.validate(incoming).err().unwrap_or_default();
        let diff = if problems.is_empty() && mode != ImportMode::Skip {
            let (_, local) = self.local(conn)?;
            let incoming = serde_json::from_value(incoming.clone())?;
            match mode {
                ImportMode::Merge => SectionDiff::Keyed(T::merge(local, incoming).counts),
                _ => T::diff(&local, &incoming),
            }
        } else {
            SectionDiff::Fields(Vec::new())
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
        let (mut raw, local) = self.local(tx)?;
        let value: T = serde_json::from_value(incoming.clone())?;
        let extra: Map<String, Value> = serde_json::from_value(incoming)?;
        let (data, counts) = match mode {
            ImportMode::Skip => return Ok(ImportCounts::default()),
            ImportMode::Merge => {
                raw.extend(extra);
                let merged = T::merge(local, value);
                (overlay(raw, &merged.value)?, merged.counts)
            }
            ImportMode::Overwrite => {
                let counts = T::diff(&local, &value).into_counts();
                (overlay(extra, &value)?, counts)
            }
        };
        tx.put_section(T::NAME, T::SCHEMA, &data)?;
        Ok(counts)
    }
    fn summary(&self, data: &Value) -> String {
        serde_json::from_value::<T>(data.clone())
            .map_or_else(|_| T::NAME.to_owned(), |v| TestDocument::summary(&v))
    }
}

/// `base` with the fields of `value` laid over it.
fn overlay<T: JsonDocument>(mut base: Map<String, Value>, value: &T) -> Result<Value, StoreError> {
    let known: Map<String, Value> = serde_json::from_value(serde_json::to_value(value)?)?;
    base.extend(known);
    Ok(Value::Object(base))
}

/// A list section merged by `id`, shaped like the real `sources`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Sources {
    sources: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Source {
    id: String,
    name: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl JsonDocument for Sources {
    const NAME: &'static str = "sources";
    const SCHEMA: u32 = 1;
    const MODES: &'static [ImportMode] =
        &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let m = merge_by_key(local.sources, incoming.sources, |s| s.id.clone());
        Merged {
            value: Sources { sources: m.value },
            counts: m.counts,
        }
    }

    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        SectionDiff::Keyed(diff_by_key(&local.sources, &incoming.sources, |s| {
            s.id.clone()
        }))
    }
}

impl TestDocument for Sources {
    fn check(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (i, s) in self.sources.iter().enumerate() {
            if self.sources[..i].iter().any(|t| t.id == s.id) {
                problems.push(
                    Problem::new(ProblemCode::DuplicateKey, format!("id {:?} repeats", s.id))
                        .at(format!("sources[{i}].id")),
                );
            }
        }
        problems
    }

    fn summary(&self) -> String {
        let names: Vec<&str> = self.sources.iter().map(|s| s.name.as_str()).collect();
        format!("{} sources: {}", self.sources.len(), names.join(", "))
    }
}

/// A field section at schema 2; schema 1 called `step_s` `step`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Monitor {
    step_s: f64,
    sound: bool,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor {
            step_s: 30.0,
            sound: true,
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
            obj.insert("step_s".into(), step);
        }
        Ok(data)
    }
}

impl TestDocument for Monitor {
    fn check(&self) -> Vec<Problem> {
        if (1.0..=600.0).contains(&self.step_s) {
            return Vec::new();
        }
        vec![
            Problem::new(
                ProblemCode::InvalidValue,
                format!("must be between 1 and 600, got {}", self.step_s),
            )
            .at("step_s"),
        ]
    }
}

/// Not exported by default, like the real `window`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Window {
    windows: Map<String, Value>,
}

impl JsonDocument for Window {
    const NAME: &'static str = "window";
    const SCHEMA: u32 = 1;
    const DEFAULT_EXPORT: bool = false;
}

impl TestDocument for Window {}

/// Writes its section, then fails: the whole apply must roll back.
struct Failing;

impl SectionCodec<String> for Failing {
    fn name(&self) -> &'static str {
        "failing"
    }
    fn schema(&self) -> u32 {
        1
    }
    fn modes(&self) -> &'static [ImportMode] {
        &[ImportMode::Overwrite, ImportMode::Skip]
    }
    fn migrate(&self, _from: u32, data: Value) -> Result<Value, SectionError> {
        Ok(data)
    }
    fn validate(&self, _data: &Value) -> Result<(), Vec<Problem>> {
        Ok(())
    }
    fn export(
        &self,
        _conn: &Connection,
        _opts: &qn_store::ExportOptions,
    ) -> Result<Value, StoreError> {
        Ok(json!({}))
    }
    fn preview(
        &self,
        _conn: &Connection,
        _incoming: &Value,
        mode: ImportMode,
    ) -> Result<SectionPreview, StoreError> {
        Ok(SectionPreview {
            mode,
            diff: SectionDiff::Fields(vec!["x".into()]),
            problems: Vec::new(),
        })
    }
    fn import(
        &self,
        tx: &mut WriteTx<'_>,
        incoming: Value,
        _mode: ImportMode,
    ) -> Result<ImportCounts, StoreError> {
        tx.put_section("failing", 1, &incoming)?;
        Err(StoreError::Section {
            section: "failing".into(),
            source: SectionError::Invalid("the disk is full".into()),
        })
    }
    fn summary(&self, _data: &Value) -> String {
        "failing".into()
    }
}

const SOURCES: TestSection<Sources> = TestSection(PhantomData);
const MONITOR: TestSection<Monitor> = TestSection(PhantomData);
const WINDOW: TestSection<Window> = TestSection(PhantomData);

fn codecs() -> Vec<&'static dyn SectionCodec<String>> {
    vec![&SOURCES, &MONITOR, &WINDOW]
}

// ---------------------------------------------------------------- helpers

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(bytes).expect("gzip");
    gz.finish().expect("gzip")
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut out).expect("gunzip");
    out
}

/// A plain-JSON archive holding `sections`.
fn archive_json(sections: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "format": ARCHIVE_FORMAT,
        "version": 1,
        "app_version": "26.1.0-test",
        "created": "2026-12-15T02:36:12Z",
        "sections": sections,
    }))
    .expect("json")
}

fn codes(problems: &[Problem]) -> Vec<ProblemCode> {
    problems.iter().map(|p| p.code).collect()
}

fn read_err(bytes: &[u8]) -> Vec<ProblemCode> {
    codes(&read_archive(bytes).expect_err("the file must be refused"))
}

fn store() -> Store {
    Store::in_memory().expect("in-memory store")
}

fn put(store: &Store, section: &str, schema: u32, data: Value) {
    store
        .write(|tx| tx.put_section(section, schema, &data))
        .expect("write");
}

fn data_of(store: &Store, section: &str) -> Option<Value> {
    store.section(section).expect("read").map(|s| s.data)
}

fn plan(entries: &[(&str, ImportMode)]) -> ImportPlan {
    entries
        .iter()
        .map(|(name, mode)| ((*name).to_owned(), *mode))
        .collect()
}

fn source(id: &str, name: &str) -> Value {
    json!({ "id": id, "name": name, "endpoint": format!("{id}.example:18000") })
}

// ------------------------------------------------------------ file level

#[test]
fn every_file_level_error_code_has_a_broken_fixture() {
    for (file, code) in [
        ("broken-not-gzip-or-json.txt", ProblemCode::NotGzipOrJson),
        ("broken-corrupt-gzip.json.gz", ProblemCode::CorruptGzip),
        ("broken-invalid-json.json.gz", ProblemCode::InvalidJson),
        ("broken-not-an-archive.json.gz", ProblemCode::NotAnArchive),
        (
            "broken-unsupported-version.json.gz",
            ProblemCode::UnsupportedVersion,
        ),
        ("broken-too-large.json.gz", ProblemCode::TooLarge),
        ("broken-missing-field.json.gz", ProblemCode::MissingField),
    ] {
        let problems = read_archive(&fixture(file)).expect_err(file);
        assert!(!problems.is_empty(), "{file}");
        assert!(
            problems.iter().all(|p| p.code == code),
            "{file}: expected {code:?}, got {problems:?}"
        );
        assert!(problems.iter().all(|p| p.section.is_none()), "{file}");
    }
}

#[test]
fn file_level_messages_say_where_and_what() {
    let invalid = read_archive(&fixture("broken-invalid-json.json.gz")).expect_err("invalid");
    assert!(
        invalid[0].message.starts_with("line "),
        "{}",
        invalid[0].message
    );
    assert!(
        invalid[0].message.contains("column"),
        "{}",
        invalid[0].message
    );

    let missing = read_archive(&fixture("broken-missing-field.json.gz")).expect_err("missing");
    let paths: Vec<_> = missing.iter().filter_map(|p| p.path.as_deref()).collect();
    assert_eq!(paths, ["created", "sections"]);

    let version = read_archive(&fixture("broken-unsupported-version.json.gz")).expect_err("v2");
    assert_eq!(version[0].path.as_deref(), Some("version"));
    assert!(version[0].message.contains('2'), "{}", version[0].message);
}

#[test]
fn other_ways_a_file_is_refused() {
    // Empty, binary, and JSON that is not an object.
    assert_eq!(read_err(b""), [ProblemCode::NotGzipOrJson]);
    assert_eq!(read_err(b"\x89PNG\r\n\x1a\n"), [ProblemCode::NotGzipOrJson]);
    assert_eq!(read_err(b"[1, 2]"), [ProblemCode::NotAnArchive]);
    assert_eq!(read_err(b"{\"format\": "), [ProblemCode::InvalidJson]);
    // Gzip whose content is not JSON is still invalid JSON, not "not gzip".
    assert_eq!(read_err(&gzip(b"hello")), [ProblemCode::InvalidJson]);
    // A truncated gzip stream.
    let gz = gzip(&archive_json(json!({})));
    assert_eq!(read_err(&gz[..gz.len() - 6]), [ProblemCode::CorruptGzip]);
    // Wrong format, missing format, version of the wrong type.
    let mut v: Value = serde_json::from_slice(&archive_json(json!({}))).expect("json");
    v["format"] = json!("quakeneko-workspace");
    assert_eq!(
        read_err(&serde_json::to_vec(&v).expect("json")),
        [ProblemCode::NotAnArchive]
    );
    v["format"] = json!(ARCHIVE_FORMAT);
    v["version"] = json!("1");
    assert_eq!(
        read_err(&serde_json::to_vec(&v).expect("json")),
        [ProblemCode::UnsupportedVersion]
    );
    v["version"] = json!(1);
    v["sections"] = json!([]);
    v["app_version"] = json!(26);
    assert_eq!(
        read_err(&serde_json::to_vec(&v).expect("json")),
        [ProblemCode::MissingField, ProblemCode::MissingField]
    );
    // An empty `sections` is a valid archive.
    let empty = read_archive(&archive_json(json!({}))).expect("empty archive");
    assert!(empty.sections.is_empty());
}

#[test]
fn the_sources_only_fixture_reads_and_previews() {
    let archive = read_archive(&fixture("sources-only-v1.json.gz")).expect("fixture reads");
    assert_eq!(archive.version, 1);
    assert_eq!(archive.app_version, "26.1.0-26w50a");
    assert_eq!(archive.created, "2026-12-15T02:36:12Z");
    assert!(archive.compressed);
    assert_eq!(archive.sections.len(), 1);
    let section = &archive.sections[0];
    assert_eq!(
        (section.name.as_str(), section.schema),
        ("sources", Some(1))
    );
    assert!(section.problems.is_empty());
    assert_eq!(section.data["sources"].as_array().map(Vec::len), Some(4));

    let store = store();
    let p = preview(&store, &codecs(), &archive).expect("preview");
    assert_eq!(p.file.version, 1);
    assert_eq!(p.file.app_version, "26.1.0-26w50a");
    let s = &p.sections[0];
    assert!(s.known && s.importable && s.selected, "{s:?}");
    assert_eq!(s.default_mode, ImportMode::Merge);
    assert_eq!(
        s.modes,
        [ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip]
    );
    assert_eq!(
        s.summary.as_deref(),
        Some("4 sources: EarthScope, ExpTech Studio, GEOFON (GFZ), Local Winston (WWS)")
    );
    assert_eq!(
        s.diff,
        SectionDiff::Keyed(ImportCounts {
            added: 4,
            ..ImportCounts::default()
        })
    );
    assert_eq!(
        s.bytes,
        serde_json::to_vec(&json!({"schema": 1, "data": section.data}))
            .expect("json")
            .len()
    );

    let applied = apply(&store, &codecs(), &archive, &p.default_plan()).expect("apply");
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].counts.added, 4);
    // Unknown fields of each source are kept.
    let stored = data_of(&store, "sources").expect("stored");
    assert_eq!(stored, section.data);
}

#[test]
fn plain_json_is_accepted() {
    let gz = fixture("sources-only-v1.json.gz");
    let compressed = read_archive(&gz).expect("gzip");
    let text = gunzip(&gz);
    let plain = read_archive(&text).expect("plain JSON");
    assert!(!plain.compressed);
    assert_eq!(plain.sections, compressed.sections);
    // A byte-order mark and any whitespace are accepted too.
    let mut bom = b"\xEF\xBB\xBF\n\t ".to_vec();
    bom.extend_from_slice(
        &serde_json::to_vec(&serde_json::from_slice::<Value>(&text).expect("json"))
            .expect("compact"),
    );
    assert_eq!(
        read_archive(&bom).expect("BOM").sections,
        compressed.sections
    );
}

/// Counts the bytes taken from an endless input.
struct Counting<R> {
    inner: R,
    taken: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.taken += n as u64;
        Ok(n)
    }
}

#[test]
fn too_large_stops_reading() {
    let limits = Limits {
        compressed: 1024,
        ..Limits::default()
    };
    // An endless file: reading stops one byte past the limit.
    let mut endless = Counting {
        inner: io::repeat(b' '),
        taken: 0,
    };
    let problems = read_archive_from(&mut endless, &limits).expect_err("endless input");
    assert_eq!(codes(&problems), [ProblemCode::TooLarge]);
    assert_eq!(endless.taken, 1025);

    // A small gzip that expands past the uncompressed limit.
    let mut doc = b"{\"pad\": \"".to_vec();
    doc.resize(4 << 20, b'x');
    doc.extend_from_slice(b"\"}");
    let bomb = gzip(&doc);
    assert!(bomb.len() < 64 << 10, "the bomb compresses well");
    let small = Limits {
        uncompressed: 64 << 10,
        ..Limits::default()
    };
    assert_eq!(
        codes(&read_archive_with(&bomb, &small).expect_err("bomb")),
        [ProblemCode::TooLarge]
    );
    // Plain JSON longer than the uncompressed limit.
    assert_eq!(
        codes(&read_archive_with(&doc, &small).expect_err("plain")),
        [ProblemCode::TooLarge]
    );

    // Nesting: 64 levels pass, 65 fail; brackets inside strings do not count.
    // `total` levels: the top object, `sections`, the envelope and `data`,
    // then arrays.
    let nested = |total: usize| {
        let arrays = total - 4;
        let deep: Value =
            serde_json::from_str(&format!("{}{}", "[".repeat(arrays), "]".repeat(arrays)))
                .expect("json");
        archive_json(json!({ "x": { "schema": 1, "data": { "v": "[[[[[[[[", "deep": deep } } }))
    };
    assert!(read_archive(&nested(64)).is_ok());
    assert_eq!(read_err(&nested(65)), [ProblemCode::TooLarge]);
}

// ---------------------------------------------------------- section level

#[test]
fn unknown_sections_and_fields_are_ignored_with_a_warning() {
    let mut doc: Value = serde_json::from_slice(&archive_json(json!({
        "sources": { "schema": 1, "data": { "sources": [source("a", "A")] }, "note": "kept by hand" },
        "telemetry": { "schema": 1, "data": { "enabled": true } },
    })))
    .expect("json");
    doc["comment"] = json!("an unknown top-level field");
    let archive = read_archive(&serde_json::to_vec(&doc).expect("json")).expect("reads");
    let store = store();
    let p = preview(&store, &codecs(), &archive).expect("preview");
    let names: Vec<_> = p.sections.iter().map(|s| s.section.as_str()).collect();
    assert_eq!(names, ["sources", "telemetry"]);
    let telemetry = &p.sections[1];
    assert!(!telemetry.known && !telemetry.importable && !telemetry.selected);
    assert_eq!(codes(&telemetry.problems), [ProblemCode::UnknownSection]);
    assert!(telemetry.problems[0].code.is_warning());
    assert!(telemetry.modes.is_empty());
    // Without a codec there is nothing to summarise the data with.
    assert_eq!(telemetry.summary, None);
    assert!(p.sections[0].importable && p.sections[0].selected);

    let applied = apply(&store, &codecs(), &archive, &p.default_plan()).expect("apply");
    assert_eq!(applied.len(), 1);
    assert!(store.section("telemetry").expect("read").is_none());
}

#[test]
fn a_newer_schema_section_is_disabled_and_the_others_stay_importable() {
    let archive = read_archive(&archive_json(json!({
        "monitor": { "schema": 3, "data": { "step_s": 10, "gpu_picker": true } },
        "sources": { "schema": 1, "data": { "sources": [source("a", "A")] } },
    })))
    .expect("reads");
    let store = store();
    put(
        &store,
        "monitor",
        2,
        json!({ "step_s": 45.0, "sound": false }),
    );
    let before = store.revision().expect("revision");
    let p = preview(&store, &codecs(), &archive).expect("preview");
    let monitor = p
        .sections
        .iter()
        .find(|s| s.section == "monitor")
        .expect("monitor");
    assert_eq!(codes(&monitor.problems), [ProblemCode::NewerSchema]);
    assert!(!monitor.importable && !monitor.selected);
    // A disabled section is still summarised from the file's data.
    assert_eq!(monitor.summary.as_deref(), Some("monitor"));
    assert_eq!(monitor.diff, SectionDiff::Fields(Vec::new()));
    assert_eq!(p.default_plan(), plan(&[("sources", ImportMode::Merge)]));

    // Asking for it anyway changes nothing at all.
    let err = apply(
        &store,
        &codecs(),
        &archive,
        &plan(&[
            ("sources", ImportMode::Merge),
            ("monitor", ImportMode::Overwrite),
        ]),
    )
    .expect_err("newer schema");
    let ApplyError::Problems(problems) = err else {
        panic!("expected problems, got {err:?}");
    };
    assert_eq!(codes(&problems), [ProblemCode::NewerSchema]);
    assert_eq!(problems[0].section.as_deref(), Some("monitor"));
    assert_eq!(store.revision().expect("revision"), before);
    assert!(store.section("sources").expect("read").is_none());

    apply(&store, &codecs(), &archive, &p.default_plan()).expect("the rest applies");
    assert_eq!(
        data_of(&store, "monitor"),
        Some(json!({ "step_s": 45.0, "sound": false }))
    );
    assert!(data_of(&store, "sources").is_some());
}

#[test]
fn an_older_schema_is_migrated_forward() {
    let archive = read_archive(&archive_json(json!({
        "monitor": { "schema": 1, "data": { "step": 45.0, "sound": true } },
    })))
    .expect("reads");
    let store = store();
    let p = preview(&store, &codecs(), &archive).expect("preview");
    assert_eq!(
        p.sections[0].diff,
        SectionDiff::Fields(vec!["step_s".into()])
    );
    let applied = apply(&store, &codecs(), &archive, &p.default_plan()).expect("apply");
    assert_eq!(applied[0].counts.changed, 1);
    let row = store.section("monitor").expect("read").expect("row");
    assert_eq!(row.schema, 2);
    assert_eq!(row.data, json!({ "step_s": 45.0, "sound": true }));
}

#[test]
fn invalid_section_envelopes_disable_only_that_section() {
    let archive = read_archive(&archive_json(json!({
        "sources": { "schema": 0, "data": { "sources": [] } },
        "monitor": { "schema": 2, "data": [1, 2] },
        "window": "not an envelope",
        "telemetry": { "schema": 1.5, "data": {} },
    })))
    .expect("an archive with bad sections still reads");
    let by_name = |n: &str| archive.section(n).expect(n);
    assert_eq!(
        by_name("sources").problems[0].path.as_deref(),
        Some("schema")
    );
    assert_eq!(by_name("monitor").problems[0].path.as_deref(), Some("data"));
    assert_eq!(
        codes(&by_name("window").problems),
        [ProblemCode::InvalidSection]
    );

    let p = preview(&store(), &codecs(), &archive).expect("preview");
    for s in &p.sections {
        if s.known {
            assert_eq!(
                codes(&s.problems),
                [ProblemCode::InvalidSection],
                "{}",
                s.section
            );
            assert!(!s.importable, "{}", s.section);
            // Data that is not an object has no summary.
            let object = s.section == "sources";
            assert_eq!(s.summary.is_some(), object, "{}", s.section);
        } else {
            assert_eq!(codes(&s.problems), [ProblemCode::UnknownSection]);
        }
    }
}

#[test]
fn invalid_values_and_duplicate_keys_block_their_section() {
    let archive = read_archive(&archive_json(json!({
        "monitor": { "schema": 2, "data": { "step_s": 0 } },
        "sources": { "schema": 1, "data": { "sources": [source("a", "A"), source("a", "B")] } },
        "window": { "schema": 1, "data": { "windows": { "main": { "x": 1 } } } },
    })))
    .expect("reads");
    let p = preview(&store(), &codecs(), &archive).expect("preview");
    let get = |n: &str| p.sections.iter().find(|s| s.section == n).expect(n);
    let monitor = get("monitor");
    assert_eq!(codes(&monitor.problems), [ProblemCode::InvalidValue]);
    assert_eq!(monitor.problems[0].path.as_deref(), Some("step_s"));
    assert_eq!(monitor.problems[0].section.as_deref(), Some("monitor"));
    assert_eq!(
        monitor.problems[0].message,
        "must be between 1 and 600, got 0"
    );
    let sources = get("sources");
    assert_eq!(codes(&sources.problems), [ProblemCode::DuplicateKey]);
    assert_eq!(sources.problems[0].path.as_deref(), Some("sources[1].id"));
    assert!(get("window").importable);
    assert_eq!(p.default_plan(), plan(&[("window", ImportMode::Overwrite)]));
}

#[test]
fn a_section_that_changes_nothing_is_not_ticked() {
    let store = store();
    put(
        &store,
        "monitor",
        2,
        json!({ "step_s": 30.0, "sound": true }),
    );
    let archive = read_archive(&archive_json(json!({
        "monitor": { "schema": 2, "data": { "step_s": 30.0, "sound": true } },
    })))
    .expect("reads");
    let p = preview(&store, &codecs(), &archive).expect("preview");
    assert!(p.sections[0].importable && !p.sections[0].selected);
    assert!(p.default_plan().is_empty());
}

// ------------------------------------------------------------------ apply

#[test]
fn a_failing_codec_rolls_back_the_whole_apply() {
    let store = store();
    put(
        &store,
        "monitor",
        2,
        json!({ "step_s": 45.0, "sound": false }),
    );
    let before = store.revision().expect("revision");
    let changes = store.subscribe();
    let archive = read_archive(&archive_json(json!({
        "sources": { "schema": 1, "data": { "sources": [source("a", "A")] } },
        "monitor": { "schema": 2, "data": { "step_s": 60.0, "sound": true } },
        "failing": { "schema": 1, "data": { "x": 1 } },
    })))
    .expect("reads");
    let failing = Failing;
    let all: Vec<&dyn SectionCodec<String>> = vec![&SOURCES, &MONITOR, &failing];
    let err = apply(
        &store,
        &all,
        &archive,
        &plan(&[
            ("sources", ImportMode::Overwrite),
            ("monitor", ImportMode::Overwrite),
            ("failing", ImportMode::Overwrite),
        ]),
    )
    .expect_err("the last codec fails");
    assert!(matches!(err, ApplyError::Store(_)), "{err:?}");
    assert!(err.to_string().contains("the disk is full"), "{err}");
    assert_eq!(store.revision().expect("revision"), before);
    assert!(store.section("sources").expect("read").is_none());
    assert!(store.section("failing").expect("read").is_none());
    assert_eq!(
        data_of(&store, "monitor"),
        Some(json!({ "step_s": 45.0, "sound": false }))
    );
    assert!(changes.try_recv().is_err(), "a rollback sends no change");
}

#[test]
fn merge_keeps_local_keys_and_the_file_wins() {
    let store = store();
    put(
        &store,
        "sources",
        1,
        json!({ "sources": [source("a", "A local"), source("b", "B")] }),
    );
    let archive = read_archive(&archive_json(json!({
        "sources": { "schema": 1, "data": { "sources": [source("a", "A file"), source("c", "C")] } },
    })))
    .expect("reads");
    let p = preview(&store, &codecs(), &archive).expect("preview");
    assert_eq!(
        p.sections[0].diff,
        SectionDiff::Keyed(ImportCounts {
            added: 1,
            changed: 1,
            ..ImportCounts::default()
        })
    );
    let applied = apply(&store, &codecs(), &archive, &p.default_plan()).expect("apply");
    assert_eq!(applied[0].mode, ImportMode::Merge);
    let names: Vec<String> = data_of(&store, "sources").expect("stored")["sources"]
        .as_array()
        .expect("list")
        .iter()
        .map(|s| s["name"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(names, ["A file", "B", "C"]);
}

#[test]
fn bad_plans_are_refused_before_anything_is_written() {
    let store = store();
    let archive = read_archive(&archive_json(json!({
        "monitor": { "schema": 2, "data": { "step_s": 60.0 } },
    })))
    .expect("reads");
    for (bad, code) in [
        (
            plan(&[("sources", ImportMode::Merge)]),
            ProblemCode::InvalidSection,
        ),
        (
            plan(&[("monitor", ImportMode::Merge)]),
            ProblemCode::InvalidSection,
        ),
        (
            plan(&[("telemetry", ImportMode::Overwrite)]),
            ProblemCode::UnknownSection,
        ),
    ] {
        let Err(ApplyError::Problems(problems)) = apply(&store, &codecs(), &archive, &bad) else {
            panic!("{bad:?} must be refused");
        };
        assert_eq!(codes(&problems), [code], "{bad:?}");
    }
    assert_eq!(store.revision().expect("revision"), 0);
    // Only `skip`: nothing is written, not even a revision.
    let applied = apply(
        &store,
        &codecs(),
        &archive,
        &plan(&[("monitor", ImportMode::Skip)]),
    )
    .expect("skip");
    assert!(applied.is_empty());
    assert_eq!(store.revision().expect("revision"), 0);
}

// ----------------------------------------------------------------- export

fn options() -> ArchiveOptions {
    // 2026-12-15T02:36:12Z
    ArchiveOptions::new("26.1.0-26w50a", 1_797_302_172)
}

#[test]
fn export_writes_the_documented_envelope() {
    let store = store();
    put(
        &store,
        "sources",
        1,
        json!({ "sources": [source("a", "A")] }),
    );
    put(
        &store,
        "window",
        1,
        json!({ "windows": { "main": { "x": 0 } } }),
    );
    let out = export(&store, &codecs(), None, &options()).expect("export");
    // `window` is not exported by default; `monitor` is, with its defaults.
    assert_eq!(out.sections, ["sources", "monitor"]);
    assert_eq!(&out.bytes[..2], &[0x1f, 0x8b]);
    let text = String::from_utf8(gunzip(&out.bytes)).expect("utf-8");
    assert!(
        text.starts_with(
            "{\n  \"format\": \"quakeneko-settings\",\n  \"version\": 1,\n  \"app_version\": \
             \"26.1.0-26w50a\",\n  \"created\": \"2026-12-15T02:36:12Z\",\n  \"sections\": {\n"
        ),
        "{text}"
    );
    assert!(text.ends_with("}\n"));
    let doc: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(
        doc["sections"]["monitor"],
        json!({ "schema": 2, "data": { "step_s": 30.0, "sound": true } })
    );
    assert!(doc["sections"].get("window").is_none());

    // Explicit sections, uncompressed.
    let plain = export(
        &store,
        &codecs(),
        Some(&["window"]),
        &ArchiveOptions {
            compress: false,
            ..options()
        },
    )
    .expect("plain export");
    assert_eq!(plain.sections, ["window"]);
    let doc: Value = serde_json::from_slice(&plain.bytes).expect("plain JSON");
    assert_eq!(doc["sections"]["window"]["data"]["windows"]["main"]["x"], 0);

    let err = export(&store, &codecs(), Some(&["telemetry"]), &options()).expect_err("unknown");
    assert!(err.to_string().contains("telemetry"), "{err}");
}

#[test]
fn export_then_overwrite_import_leaves_the_store_unchanged() {
    let store = store();
    put(
        &store,
        "sources",
        1,
        json!({ "sources": [source("a", "A"), source("b", "B")], "added_later": [1, 2] }),
    );
    put(
        &store,
        "monitor",
        2,
        json!({ "step_s": 45.0, "sound": false, "future": "kept" }),
    );
    put(
        &store,
        "window",
        1,
        json!({ "windows": { "main": { "x": 0, "y": 66 } } }),
    );
    let rows = |store: &Store| -> Vec<(String, u32, Value)> {
        ["sources", "monitor", "window"]
            .iter()
            .map(|n| {
                let row = store.section(n).expect("read").expect("row");
                (row.section, row.schema, row.data)
            })
            .collect()
    };
    let before = rows(&store);
    let revision = store.revision().expect("revision");

    let out = export(
        &store,
        &codecs(),
        Some(&["sources", "monitor", "window"]),
        &options(),
    )
    .expect("export");
    let archive = read_archive(&out.bytes).expect("own export reads");
    let p = preview(&store, &codecs(), &archive).expect("preview");
    assert!(
        p.sections.iter().all(|s| s.importable && !s.selected),
        "{p:?}"
    );
    let applied = apply(
        &store,
        &codecs(),
        &archive,
        &plan(&[
            ("sources", ImportMode::Overwrite),
            ("monitor", ImportMode::Overwrite),
            ("window", ImportMode::Overwrite),
        ]),
    )
    .expect("apply");
    assert!(applied.iter().all(|a| a.counts.is_noop()), "{applied:?}");
    assert_eq!(rows(&store), before);
    assert_eq!(store.revision().expect("revision"), revision + 1);
}

// ---------------------------------------------------------- small helpers

#[test]
fn userinfo_is_removed_from_urls() {
    for (url, want) in [
        ("https://user:pass@host/", Some("https://host/")),
        (
            "https://user@host:8443/fdsnws?x=1",
            Some("https://host:8443/fdsnws?x=1"),
        ),
        (
            "http://a%40b:p%3Ass@service.example",
            Some("http://service.example"),
        ),
        (
            "seedlink://u:p@ring.example:18000",
            Some("seedlink://ring.example:18000"),
        ),
        ("user:secret@ring.example:18000", Some("ring.example:18000")),
        ("https://user:p@ss@host/path@x", Some("https://host/path@x")),
        ("https://service.earthscope.org", None),
        ("rtserve.earthscope.org:18000", None),
        ("https://host/path?mail=a@b", None),
        ("", None),
    ] {
        assert_eq!(redact_userinfo(url).as_deref(), want, "{url}");
    }
}

#[test]
fn file_name_and_created_time() {
    // 2026-12-15T02:36:12Z is 10:36 in Taipei.
    assert_eq!(
        archive_file_name(1_797_302_172.9, 8 * 3600),
        "quakeneko-20261215-1036.json.gz"
    );
    assert_eq!(
        archive_file_name(1_797_302_172.0, 0),
        "quakeneko-20261215-0236.json.gz"
    );
    // The display day can differ from the UTC day.
    assert_eq!(
        archive_file_name(1_797_292_800.0 - 1.0, 8 * 3600),
        "quakeneko-20261215-0759.json.gz"
    );
    assert_eq!(archive_file_name(0.0, 0), "quakeneko-19700101-0000.json.gz");
    assert_eq!(format_rfc3339_utc(1_797_302_172), "2026-12-15T02:36:12Z");
    assert_eq!(format_rfc3339_utc(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(format_rfc3339_utc(-1), "1969-12-31T23:59:59Z");
}
