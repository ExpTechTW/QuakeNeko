//! The settings sections and their one writer (docs/STATE.md 3.2 and R2;
//! shapes and rules in docs/SETTINGS_FORMAT.md, section 4).
//!
//! - Every section is a typed struct implementing [`ConfigSection`]; its
//!   [`ConfigCodec`] is the `qn_store::SectionCodec` the backup uses, and
//!   [`codecs`] lists them in import order (`sources` before `stations`, so
//!   history keys are checked against the imported sources).
//! - [`ConfigStore`] is the only writer of the `settings` table: `view`,
//!   `apply(ConfigCommand)`, `import_legacy`, `record_applied`, `pin` / `unpin`.
//! - [`legacy`] maps the old `localStorage` values to section data.
//!
//! The desktop shell holds the one `ConfigStore` in [`crate::SharedState`]
//! (P7). The `responses` section belongs to `responses.rs` (P15);
//! [`backup_codecs`] adds its codec for settings archives (P19).
//!
//! Rules every section follows:
//! - a missing field takes its default; unknown fields are ignored and kept
//!   in the store;
//! - engine-validated sections fail validation on a bad value (with its
//!   path) and are never repaired silently; normalisation (sorting sets,
//!   canonical NSLC text, `normalize_source`) runs after validation;
//! - NSLC strings are stored upper-case with an empty location as `--`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Debug;
use std::marker::PhantomData;
use std::net::{IpAddr, Ipv6Addr};

use crossbeam_channel::Receiver;
use qn_core::{Nslc, StationId};
use qn_store::{
    ExportOptions, ImportCounts, ImportMode, JsonDocument, Merged, Problem, ProblemCode,
    SectionCodec, SectionDiff, SectionError, SectionPreview, Store, StoreChange, StoreError,
    WriteTx, diff_by_key, diff_maps, json_size, merge_by_key, merge_maps, read_meta, read_revision,
    read_section, redact_userinfo,
};
use qn_velocity::registry::BundledModel;
use rusqlite::Connection;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::monitor::MonitorSettings;
use crate::sources::{
    BUILTIN_SOURCE_IDS, DataSourceConfig, HistorySourceOption, active_signature, builtin_sources,
    ensure_builtin_sources, history_sources, is_builtin_source, normalize_source,
};
use crate::spectro::{DEFAULT_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S, MIN_SPECTRO_WINDOW_S};

/// Sections the page imports once from `localStorage` (docs/STATE.md 3.4).
pub const LEGACY_SECTIONS: [&str; 12] = [
    "general",
    "time",
    "sources",
    "subscriptions",
    "stations",
    "monitor",
    "locate",
    "display",
    "channel_prefs",
    "map",
    "keybindings",
    "workspace",
];

/// Largest `keybindings` or `workspace` document, as compact JSON.
pub const APP_SECTION_MAX_BYTES: usize = 1 << 20;
/// Pick methods the engine knows (`locate.method`).
pub const PICK_METHODS: [&str; 2] = ["phasenet", "sta_lta"];
/// `display.row_height_px` range, CSS px.
pub const ROW_HEIGHT_RANGE: (u32, u32) = (16, 2000);
/// Longest `display.startup_span_s`, s.
pub const MAX_STARTUP_SPAN_S: f64 = 86_400.0;
/// Bounds of a spectrogram dB range.
pub const SPECTRO_DB_LIMIT: f64 = 240.0;
/// `monitor.step_s` range, s: the bounds of `MonitorSettings::validate`.
pub const MONITOR_STEP_RANGE: (f64, f64) = (1.0, 600.0);
/// `monitor.window_s` range, s.
pub const MONITOR_WINDOW_RANGE: (f64, f64) = (30.0, 3600.0);
/// `monitor.notify_magnitude` range.
pub const MONITOR_MAGNITUDE_RANGE: (f64, f64) = (-5.0, 10.0);
/// `sources[].poll_secs` range, s.
pub const POLL_RANGE: (u64, u64) = (1, 3600);

const LEGACY_META_PREFIX: &str = "legacy_imported.";
const APPLIED_SIGNATURE_META: &str = "applied_signature";

// ------------------------------------------------------------------ NSLC

/// The stored form of an NSLC: `NET.STA.LOC.CHA`, trimmed, upper-case, an
/// empty location written `--`. `None` unless there are exactly four
/// dot-separated parts with a station and a channel (the frontend's `toNslc`).
pub fn canonical_nslc(raw: &str) -> Option<String> {
    nslc_from_text(raw).map(|n| nslc_text(&n))
}

/// Parse NSLC text as [`canonical_nslc`] does, upper-cased.
pub fn nslc_from_text(raw: &str) -> Option<Nslc> {
    let parts: Vec<&str> = raw.trim().split('.').collect();
    let [net, sta, loc, cha] = parts.as_slice() else {
        return None;
    };
    let (sta, cha) = (sta.trim(), cha.trim());
    if sta.is_empty() || cha.is_empty() {
        return None;
    }
    Some(Nslc::new(
        &net.trim().to_ascii_uppercase(),
        &sta.to_ascii_uppercase(),
        &loc.trim().to_ascii_uppercase(),
        &cha.to_ascii_uppercase(),
    ))
}

/// The stored text of an NSLC (see [`canonical_nslc`]).
pub fn nslc_text(n: &Nslc) -> String {
    let loc = if n.loc.is_empty() { "--" } else { &n.loc };
    format!(
        "{}.{}.{}.{}",
        n.net.to_ascii_uppercase(),
        n.sta.to_ascii_uppercase(),
        loc.to_ascii_uppercase(),
        n.cha.to_ascii_uppercase()
    )
}

/// `NET.STA` codes: both parts present, no spaces.
fn valid_station_code(code: &str) -> bool {
    !code.chars().any(char::is_whitespace)
        && StationId::parse(code).is_some_and(|id| !id.net.is_empty() && !id.sta.is_empty())
}

// -------------------------------------------------------------- problems

fn invalid(path: impl Into<String>, message: impl Into<String>) -> Problem {
    Problem::new(ProblemCode::InvalidValue, message).at(path)
}

fn blocking(problems: &[Problem]) -> bool {
    problems.iter().any(|p| !p.code.is_warning())
}

fn tag(problems: Vec<Problem>, section: &str) -> Vec<Problem> {
    problems
        .into_iter()
        .map(|mut p| {
            p.section.get_or_insert_with(|| section.to_owned());
            p
        })
        .collect()
}

fn describe(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| {
            let at = match (&p.section, &p.path) {
                (Some(s), Some(path)) => format!("{s}.{path}: "),
                (Some(s), None) => format!("{s}: "),
                (None, Some(path)) => format!("{path}: "),
                (None, None) => String::new(),
            };
            format!("{at}{}", p.message)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn check_range(path: &str, v: f64, lo: f64, hi: f64) -> Option<Problem> {
    (!(v.is_finite() && (lo..=hi).contains(&v)))
        .then(|| invalid(path, format!("must be between {lo} and {hi}, got {v}")))
}

/// Decode a section object. When it does not deserialize, each known field
/// is tried alone on top of the defaults, so the problems name the fields.
fn decode<T: DeserializeOwned + Serialize + Default>(
    obj: &Map<String, Value>,
) -> Result<T, Vec<Problem>> {
    let whole = match serde_json::from_value::<T>(Value::Object(obj.clone())) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    let base = match serde_json::to_value(T::default()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let mut problems: Vec<Problem> = obj
        .iter()
        .filter(|(k, _)| base.contains_key(*k))
        .filter_map(|(k, v)| {
            let mut probe = base.clone();
            probe.insert(k.clone(), v.clone());
            serde_json::from_value::<T>(Value::Object(probe))
                .err()
                .map(|e| invalid(k.clone(), e.to_string()))
        })
        .collect();
    if problems.is_empty() {
        problems.push(Problem::new(ProblemCode::InvalidValue, whole.to_string()));
    }
    Err(problems)
}

fn overlay<T: Serialize>(
    section: &str,
    mut base: Map<String, Value>,
    value: &T,
) -> Result<Map<String, Value>, StoreError> {
    match serde_json::to_value(value)? {
        Value::Object(known) => {
            base.extend(known);
            Ok(base)
        }
        _ => Err(StoreError::NotAnObject {
            section: section.to_owned(),
        }),
    }
}

fn counts_of(diff: SectionDiff) -> ImportCounts {
    match diff {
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

// --------------------------------------------------------------- sections

/// One typed settings section. The [`JsonDocument`] part gives the name,
/// schema, modes, merge, diff and summary; this trait adds validation with
/// paths, normalisation and cross-section effects.
pub trait ConfigSection: JsonDocument + Clone + PartialEq + Debug {
    /// Type checks on the raw object, for fields inside lists and maps whose
    /// problems need a path deeper than the field name.
    fn check_raw(_data: &Map<String, Value>) -> Vec<Problem> {
        Vec::new()
    }

    /// Value rules (ranges, references, duplicates). Errors block a write;
    /// warnings do not.
    fn rules(&self) -> Vec<Problem> {
        Vec::new()
    }

    /// Bring a valid value to its stored form. Idempotent.
    fn normalize(&mut self) {}

    /// Resolve references against other sections before a write (and in a
    /// preview). Returns warnings such as `dropped_reference`.
    fn resolve(&mut self, _conn: &Connection) -> Result<Vec<Problem>, StoreError> {
        Ok(Vec::new())
    }

    /// What writing `value` would do to other sections, for a preview.
    fn effects(_conn: &Connection, _value: &Self) -> Result<Vec<Problem>, StoreError> {
        Ok(Vec::new())
    }

    /// Update other sections in the same write after `value` was stored.
    fn after_write(_tx: &mut WriteTx<'_>, _value: &Self) -> Result<Vec<Problem>, StoreError> {
        Ok(Vec::new())
    }

    /// Warnings about replacing `local` with `incoming`, e.g.
    /// `applies_on_restart`.
    fn notes(_local: &Self, _incoming: &Self) -> Vec<Problem> {
        Vec::new()
    }

    /// The value as an archive carries it (secrets removed).
    fn exported(&self) -> Self {
        self.clone()
    }
}

/// Check `data` at the current schema: types first (with paths), then the
/// value rules. `Ok` carries the decoded value and any warnings.
pub fn check_section<T: ConfigSection>(data: &Value) -> Result<(T, Vec<Problem>), Vec<Problem>> {
    let Value::Object(obj) = data else {
        return Err(tag(
            vec![Problem::new(
                ProblemCode::InvalidSection,
                "data must be an object",
            )],
            T::NAME,
        ));
    };
    let raw = tag(T::check_raw(obj), T::NAME);
    if blocking(&raw) {
        return Err(raw);
    }
    let value = decode::<T>(obj).map_err(|p| tag(p, T::NAME))?;
    let mut problems = raw;
    problems.extend(tag(value.rules(), T::NAME));
    if blocking(&problems) {
        Err(problems)
    } else {
        Ok((value, problems))
    }
}

/// A section as stored, read for this build.
struct Stored<T> {
    /// The stored object, which keeps unknown fields.
    raw: Map<String, Value>,
    /// The stored value, or the default.
    value: T,
    /// `settings.revision` of the row.
    revision: Option<u64>,
    /// The stored schema, when it is newer than this build knows.
    newer: Option<u32>,
}

impl<T: ConfigSection> Stored<T> {
    fn load(conn: &Connection) -> Result<Stored<T>, StoreError> {
        let Some(row) = read_section(conn, T::NAME)? else {
            return Ok(Stored {
                raw: Map::new(),
                value: T::default(),
                revision: None,
                newer: None,
            });
        };
        let revision = Some(row.revision);
        let fallback = |raw: Map<String, Value>, newer: Option<u32>| Stored {
            raw,
            value: T::default(),
            revision,
            newer,
        };
        if row.schema > T::SCHEMA {
            return Ok(fallback(into_object(row.data), Some(row.schema)));
        }
        let data = if row.schema < T::SCHEMA {
            match T::migrate(row.schema, row.data) {
                Ok(data) => data,
                Err(_) => return Ok(fallback(Map::new(), None)),
            }
        } else {
            row.data
        };
        let raw = into_object(data);
        Ok(match decode::<T>(&raw) {
            Ok(value) => Stored {
                raw,
                value,
                revision,
                newer: None,
            },
            Err(_) => fallback(raw, None),
        })
    }

    fn writable(conn: &Connection) -> Result<Stored<T>, StoreError> {
        let stored = Self::load(conn)?;
        if let Some(found) = stored.newer {
            return Err(StoreError::Section {
                section: T::NAME.to_owned(),
                source: SectionError::NewerSchema {
                    found,
                    known: T::SCHEMA,
                },
            });
        }
        Ok(stored)
    }

    /// The whole document: stored unknown fields plus every known field.
    fn document(&self) -> Result<Map<String, Value>, StoreError> {
        overlay(T::NAME, self.raw.clone(), &self.value)
    }
}

fn into_object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn put<T: ConfigSection>(
    tx: &mut WriteTx<'_>,
    raw: Map<String, Value>,
    value: &T,
) -> Result<(), StoreError> {
    let data = overlay(T::NAME, raw, value)?;
    tx.put_section(T::NAME, T::SCHEMA, &Value::Object(data))
}

/// Validate, normalise, resolve and store `data` as the whole section,
/// keeping the unknown fields of `data`. Returns the stored value and the
/// warnings.
fn write_whole<T: ConfigSection>(
    tx: &mut WriteTx<'_>,
    data: Map<String, Value>,
) -> Result<(T, Vec<Problem>), ConfigError> {
    Stored::<T>::writable(tx)?;
    let data = Value::Object(data);
    let (mut value, mut warnings) = check_section::<T>(&data).map_err(ConfigError::Invalid)?;
    value.normalize();
    warnings.extend(tag(value.resolve(tx)?, T::NAME));
    put(tx, into_object(data), &value)?;
    warnings.extend(T::after_write(tx, &value)?);
    Ok((value, warnings))
}

/// Store `value` over the stored document (keeping its unknown fields),
/// after the value rules. For the store's own edits.
fn write_value<T: ConfigSection>(
    tx: &mut WriteTx<'_>,
    mut value: T,
) -> Result<Vec<Problem>, ConfigError> {
    let stored = Stored::<T>::writable(tx)?;
    let problems = tag(value.rules(), T::NAME);
    if blocking(&problems) {
        return Err(ConfigError::Invalid(problems));
    }
    value.normalize();
    let mut warnings = problems;
    warnings.extend(tag(value.resolve(tx)?, T::NAME));
    put(tx, stored.raw, &value)?;
    warnings.extend(T::after_write(tx, &value)?);
    Ok(warnings)
}

/// The `qn_store::SectionCodec` of a [`ConfigSection`].
pub struct ConfigCodec<T>(PhantomData<fn() -> T>);

impl<T> ConfigCodec<T> {
    pub const fn new() -> Self {
        ConfigCodec(PhantomData)
    }
}

impl<T> Default for ConfigCodec<T> {
    fn default() -> Self {
        ConfigCodec::new()
    }
}

impl<T: ConfigSection> SectionCodec for ConfigCodec<T> {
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
        match check_section::<T>(data) {
            Ok((_, warnings)) if warnings.is_empty() => Ok(()),
            Ok((_, warnings)) => Err(warnings),
            Err(problems) => Err(problems),
        }
    }

    fn export(&self, conn: &Connection, _opts: &ExportOptions) -> Result<Value, StoreError> {
        let stored = Stored::<T>::writable(conn)?;
        Ok(Value::Object(overlay(
            T::NAME,
            stored.raw,
            &stored.value.exported(),
        )?))
    }

    fn preview(
        &self,
        conn: &Connection,
        incoming: &Value,
        mode: ImportMode,
    ) -> Result<SectionPreview, StoreError> {
        let empty = |problems| SectionPreview {
            mode,
            diff: SectionDiff::Fields(Vec::new()),
            problems,
        };
        let mut problems = Vec::new();
        if mode != ImportMode::Skip && !T::MODES.contains(&mode) {
            problems.push(
                Problem::new(
                    ProblemCode::InvalidSection,
                    format!("import mode {mode:?} is not allowed"),
                )
                .with_section(T::NAME),
            );
        }
        let local = Stored::<T>::load(conn)?;
        if local.newer.is_some() {
            problems.push(
                Problem::new(
                    ProblemCode::NewerSchema,
                    "the stored section was written by a newer QuakeNeko",
                )
                .with_section(T::NAME),
            );
        }
        let (mut value, warnings) = match check_section::<T>(incoming) {
            Ok(checked) => checked,
            Err(p) => {
                problems.extend(p);
                return Ok(empty(problems));
            }
        };
        problems.extend(warnings);
        if blocking(&problems) || mode == ImportMode::Skip {
            return Ok(empty(problems));
        }
        value.normalize();
        problems.extend(tag(value.resolve(conn)?, T::NAME));
        let (diff, result) = match mode {
            ImportMode::Merge => {
                let merged = T::merge(local.value.clone(), value);
                (SectionDiff::Keyed(merged.counts), merged.value)
            }
            _ => (T::diff(&local.value, &value), value),
        };
        problems.extend(tag(T::notes(&local.value, &result), T::NAME));
        problems.extend(T::effects(conn, &result)?);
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
        if mode == ImportMode::Skip {
            return Ok(ImportCounts::default());
        }
        let refuse = |message: String| StoreError::Section {
            section: T::NAME.to_owned(),
            source: SectionError::Invalid(message),
        };
        if !T::MODES.contains(&mode) {
            return Err(refuse(format!("import mode {mode:?} is not allowed")));
        }
        let local = Stored::<T>::writable(tx)?;
        let (mut value, _) = check_section::<T>(&incoming).map_err(|p| refuse(describe(&p)))?;
        value.normalize();
        value.resolve(tx)?;
        let incoming_raw = into_object(incoming);
        let (raw, value, counts) = match mode {
            ImportMode::Merge => {
                // Unknown fields: the file's win, local ones are kept.
                let mut base = local.raw;
                base.extend(incoming_raw);
                let merged = T::merge(local.value, value);
                (base, merged.value, merged.counts)
            }
            _ => {
                let counts = counts_of(T::diff(&local.value, &value));
                (incoming_raw, value, counts)
            }
        };
        put(tx, raw, &value)?;
        T::after_write(tx, &value)?;
        Ok(counts)
    }

    fn summary(&self, data: &Value) -> String {
        data.as_object()
            .and_then(|m| decode::<T>(m).ok())
            .map_or_else(|| T::NAME.to_owned(), |v| v.summary())
    }
}

// ----------------------------------------------------------------- general

/// `general.locale`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "ja")]
    Ja,
}

/// `general.timezone`: the display timezone of every time label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayTimeZone {
    #[default]
    Taipei,
    Utc,
}

impl DisplayTimeZone {
    /// Seconds east of UTC.
    pub fn utc_offset_s(self) -> i32 {
        match self {
            DisplayTimeZone::Taipei => 8 * 3600,
            DisplayTimeZone::Utc => 0,
        }
    }
}

/// `general.theme`. Dark by default: the look of builds before the
/// settings store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    System,
    Light,
    #[default]
    Dark,
}

/// App-wide appearance and shell behaviour (format 4.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub locale: Locale,
    pub timezone: DisplayTimeZone,
    pub theme: Theme,
    pub run_in_background: bool,
    /// Applies at the next launch.
    pub hardware_acceleration: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        GeneralSettings {
            locale: Locale::default(),
            timezone: DisplayTimeZone::default(),
            theme: Theme::default(),
            run_in_background: true,
            hardware_acceleration: true,
        }
    }
}

impl JsonDocument for GeneralSettings {
    const NAME: &'static str = "general";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        format!(
            "{}, {}, {} theme",
            enum_text(&self.locale),
            enum_text(&self.timezone),
            enum_text(&self.theme)
        )
    }
}

impl ConfigSection for GeneralSettings {
    fn notes(local: &Self, incoming: &Self) -> Vec<Problem> {
        if local.hardware_acceleration == incoming.hardware_acceleration {
            return Vec::new();
        }
        vec![
            Problem::new(
                ProblemCode::AppliesOnRestart,
                "hardware acceleration changes at the next launch",
            )
            .at("hardware_acceleration"),
        ]
    }
}

fn enum_text<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        _ => String::new(),
    }
}

// -------------------------------------------------------------------- time

/// `time` (format 4.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeSettings {
    /// `None`: the built-in server (`time.exptech.com.tw`, then `time.apple.com`).
    pub ntp_server: Option<String>,
}

impl JsonDocument for TimeSettings {
    const NAME: &'static str = "time";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        match &self.ntp_server {
            Some(host) => format!("NTP server {host}"),
            None => "the built-in NTP server".to_owned(),
        }
    }
}

impl ConfigSection for TimeSettings {
    fn rules(&self) -> Vec<Problem> {
        match &self.ntp_server {
            Some(host) => validate_ntp_server(host)
                .err()
                .map(|m| invalid("ntp_server", m))
                .into_iter()
                .collect(),
            None => Vec::new(),
        }
    }

    fn normalize(&mut self) {
        if let Some(host) = &mut self.ntp_server {
            *host = host.trim().to_owned();
        }
    }
}

/// A host name or IP literal with an optional `:port` (`[v6]:port` for
/// IPv6), after trimming: no spaces and no scheme or path. `set{time}` and
/// the legacy import check `time.ntp_server` with it.
pub fn validate_ntp_server(host: &str) -> Result<(), String> {
    let h = host.trim();
    if h.is_empty() {
        return Err("must not be empty; use null for the built-in server".into());
    }
    if h.chars().any(char::is_whitespace) {
        return Err(format!("{h:?} contains a space"));
    }
    if h.contains('/') {
        return Err(format!(
            "{h:?} must be a host name or address, without a scheme or path"
        ));
    }
    let (name, port) = if let Some(rest) = h.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return Err(format!("{h:?} has an unclosed '['"));
        };
        if addr.parse::<Ipv6Addr>().is_err() {
            return Err(format!("{addr:?} is not an IPv6 address"));
        }
        match after {
            "" => return Ok(()),
            p => match p.strip_prefix(':') {
                Some(p) => (None, Some(p)),
                None => return Err(format!("{h:?} has text after ']'")),
            },
        }
    } else if h.matches(':').count() > 1 {
        return if h.parse::<Ipv6Addr>().is_ok() {
            Ok(())
        } else {
            Err(format!("{h:?} is not a host, host:port or IPv6 address"))
        };
    } else {
        match h.split_once(':') {
            Some((n, p)) => (Some(n), Some(p)),
            None => (Some(h), None),
        }
    };
    if let Some(p) = port
        && !p.parse::<u16>().is_ok_and(|p| p > 0)
    {
        return Err(format!("port {p:?} must be between 1 and 65535"));
    }
    if let Some(name) = name {
        let ok = name.parse::<IpAddr>().is_ok()
            || (name.len() <= 253
                && name.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                }));
        if !ok {
            return Err(format!("{name:?} is not a valid host name"));
        }
    }
    Ok(())
}

// ----------------------------------------------------------------- sources

/// The `sources` section (format 4.3): the configured sources in priority
/// order. `streams` is written as NSLC text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourcesSettings {
    #[serde(with = "source_list")]
    pub sources: Vec<DataSourceConfig>,
}

impl Default for SourcesSettings {
    fn default() -> Self {
        SourcesSettings {
            sources: builtin_sources(),
        }
    }
}

/// `DataSourceConfig` lists with `streams` as NSLC text (the section and
/// view form) instead of `Nslc` objects (the engine command form). Reading
/// accepts both.
pub mod source_list {
    use serde::de::Error as _;

    use super::*;

    pub fn serialize<S: Serializer>(list: &[DataSourceConfig], s: S) -> Result<S::Ok, S::Error> {
        list.iter()
            .map(source_doc)
            .collect::<Result<Vec<_>, _>>()
            .map_err(serde::ser::Error::custom)?
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<DataSourceConfig>, D::Error> {
        Vec::<Value>::deserialize(d)?
            .into_iter()
            .map(|v| source_from_doc(v).map_err(D::Error::custom))
            .collect()
    }
}

/// One source in its section form.
pub fn source_doc(s: &DataSourceConfig) -> Result<Value, serde_json::Error> {
    let mut v = serde_json::to_value(s)?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert(
            "streams".into(),
            Value::Array(
                s.streams
                    .iter()
                    .map(|n| Value::String(nslc_text(n)))
                    .collect(),
            ),
        );
    }
    Ok(v)
}

/// One source from its section form (streams as text or objects).
pub fn source_from_doc(mut v: Value) -> Result<DataSourceConfig, String> {
    if let Some(Value::Array(streams)) = v.get_mut("streams") {
        for item in streams.iter_mut() {
            if let Value::String(text) = item {
                let n = nslc_from_text(text)
                    .ok_or_else(|| format!("stream {text:?} is not NET.STA.LOC.CHA"))?;
                *item = serde_json::to_value(n).map_err(|e| e.to_string())?;
            }
        }
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

fn valid_source_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The rules of one source, with paths under `prefix` (e.g. `sources[2]`).
fn source_rules(prefix: &str, s: &DataSourceConfig) -> Vec<Problem> {
    let mut out = Vec::new();
    if !valid_source_id(&s.id) {
        out.push(invalid(
            format!("{prefix}.id"),
            format!(
                "must be 1 to 64 characters of A-Z, a-z, 0-9, '.', '_' or '-', got {:?}",
                s.id
            ),
        ));
    }
    let name = s.name.trim().chars().count();
    if !(1..=100).contains(&name) {
        out.push(invalid(
            format!("{prefix}.name"),
            format!("must be 1 to 100 characters, got {name}"),
        ));
    }
    if s.endpoint.trim().is_empty() {
        out.push(invalid(format!("{prefix}.endpoint"), "must not be empty"));
    }
    if !(POLL_RANGE.0..=POLL_RANGE.1).contains(&s.poll_secs) {
        out.push(invalid(
            format!("{prefix}.poll_secs"),
            format!(
                "must be between {} and {}, got {}",
                POLL_RANGE.0, POLL_RANGE.1, s.poll_secs
            ),
        ));
    }
    out
}

/// Each source through `normalize_source` (the engine's own edit rules),
/// then the built-ins added back.
fn normalize_source_list(list: &[DataSourceConfig]) -> Vec<DataSourceConfig> {
    ensure_builtin_sources(
        list.iter()
            .filter_map(|s| {
                let raw = serde_json::to_value(s).ok()?;
                normalize_source(&raw, &s.id)
            })
            .collect(),
    )
}

/// True when `prefix` (the part of a history key before `|`) names one of
/// `sources`: the source itself, or its paired FDSN (`<id>-fdsn`).
fn history_source_exists(prefix: &str, sources: &[DataSourceConfig]) -> bool {
    sources.iter().any(|s| {
        s.id == prefix
            || prefix
                .strip_suffix("-fdsn")
                .is_some_and(|base| base == s.id)
    })
}

/// Drop history keys whose source is not in `sources`; returns the dropped keys.
fn prune_history(selection: &mut Vec<String>, sources: &[DataSourceConfig]) -> Vec<String> {
    let mut dropped = Vec::new();
    selection.retain(|key| {
        let keep = key
            .split_once('|')
            .is_some_and(|(prefix, _)| history_source_exists(prefix, sources));
        if !keep {
            dropped.push(key.clone());
        }
        keep
    });
    dropped
}

fn dropped_problems(dropped: &[String]) -> Vec<Problem> {
    dropped
        .iter()
        .map(|key| {
            Problem::new(
                ProblemCode::DroppedReference,
                format!("history key {key:?} names a source that does not exist; it is dropped"),
            )
            .with_section(StationsSettings::NAME)
            .at("history_selection")
        })
        .collect()
}

/// Ids of the sources whose `endpoint` or `fdsn` holds URL userinfo, which an
/// export removes (format section 6).
pub fn redacted_source_ids(sources: &[DataSourceConfig]) -> Vec<String> {
    sources
        .iter()
        .filter(|s| redact_userinfo(&s.endpoint).is_some() || redact_userinfo(&s.fdsn).is_some())
        .map(|s| s.id.clone())
        .collect()
}

impl JsonDocument for SourcesSettings {
    const NAME: &'static str = "sources";
    const SCHEMA: u32 = 1;
    const MODES: &'static [ImportMode] =
        &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let m = merge_by_key(local.sources, incoming.sources, |s| s.id.clone());
        Merged {
            value: SourcesSettings {
                sources: ensure_builtin_sources(m.value),
            },
            counts: m.counts,
        }
    }

    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        SectionDiff::Keyed(diff_by_key(&local.sources, &incoming.sources, |s| {
            s.id.clone()
        }))
    }

    fn summary(&self) -> String {
        let names: Vec<&str> = self.sources.iter().map(|s| s.name.as_str()).collect();
        format!("{} sources: {}", self.sources.len(), names.join(", "))
    }
}

impl ConfigSection for SourcesSettings {
    fn check_raw(data: &Map<String, Value>) -> Vec<Problem> {
        let Some(list) = data.get("sources") else {
            return Vec::new();
        };
        let Some(items) = list.as_array() else {
            return vec![invalid("sources", "must be an array")];
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let at = |field: &str| format!("sources[{i}].{field}");
            let Some(m) = item.as_object() else {
                out.push(invalid(format!("sources[{i}]"), "must be an object"));
                continue;
            };
            for key in ["id", "name"] {
                if !m.get(key).is_some_and(Value::is_string) {
                    out.push(invalid(at(key), "is required and must be a string"));
                }
            }
            for key in ["endpoint", "fdsn", "filter"] {
                if m.get(key).is_some_and(|v| !v.is_string()) {
                    out.push(invalid(at(key), "must be a string"));
                }
            }
            for key in [
                "enabled",
                "auto_connect",
                "discover_taiwan",
                "use_seedlink",
                "use_fdsn",
            ] {
                if m.get(key).is_some_and(|v| !v.is_boolean()) {
                    out.push(invalid(at(key), "must be true or false"));
                }
            }
            if let Some(p) = m.get("protocol")
                && p.as_str()
                    .is_none_or(|p| crate::sources::SourceProtocol::from_name(p).is_none())
            {
                out.push(invalid(
                    at("protocol"),
                    format!("must be seedlink, fdsn, winston or earthworm, got {p}"),
                ));
            }
            if let Some(p) = m.get("poll_secs")
                && p.as_u64().is_none()
            {
                out.push(invalid(
                    at("poll_secs"),
                    format!(
                        "must be an integer between {} and {}, got {p}",
                        POLL_RANGE.0, POLL_RANGE.1
                    ),
                ));
            }
            match m.get("streams") {
                None => {}
                Some(Value::Array(streams)) => {
                    for (j, s) in streams.iter().enumerate() {
                        if s.as_str().is_none_or(|t| canonical_nslc(t).is_none()) {
                            out.push(invalid(
                                format!("sources[{i}].streams[{j}]"),
                                format!("must be NET.STA.LOC.CHA text, got {s}"),
                            ));
                        }
                    }
                }
                Some(_) => out.push(invalid(at("streams"), "must be an array")),
            }
        }
        out
    }

    fn rules(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (i, s) in self.sources.iter().enumerate() {
            out.extend(source_rules(&format!("sources[{i}]"), s));
            if !seen.insert(s.id.as_str()) {
                out.push(
                    Problem::new(
                        ProblemCode::DuplicateKey,
                        format!("id {:?} is used by another source", s.id),
                    )
                    .at(format!("sources[{i}].id")),
                );
            }
        }
        out
    }

    fn normalize(&mut self) {
        self.sources = normalize_source_list(&self.sources);
    }

    fn effects(conn: &Connection, value: &Self) -> Result<Vec<Problem>, StoreError> {
        let mut stations = Stored::<StationsSettings>::load(conn)?.value;
        Ok(dropped_problems(&prune_history(
            &mut stations.history_selection,
            &value.sources,
        )))
    }

    fn after_write(tx: &mut WriteTx<'_>, value: &Self) -> Result<Vec<Problem>, StoreError> {
        let stations = Stored::<StationsSettings>::load(tx)?;
        if stations.newer.is_some() {
            return Ok(Vec::new());
        }
        let mut next = stations.value.clone();
        let dropped = prune_history(&mut next.history_selection, &value.sources);
        if !dropped.is_empty() {
            put(tx, stations.raw, &next)?;
        }
        Ok(dropped_problems(&dropped))
    }

    fn exported(&self) -> Self {
        let mut out = self.clone();
        for s in &mut out.sources {
            if let Some(clean) = redact_userinfo(&s.endpoint) {
                s.endpoint = clean;
            }
            if let Some(clean) = redact_userinfo(&s.fdsn) {
                s.fdsn = clean;
            }
        }
        out
    }
}

// ----------------------------------------------------------- subscriptions

/// Channels pinned by hand, and discovered channels turned off (format 4.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subscriptions {
    pub pinned: Vec<String>,
    pub unpinned: Vec<String>,
}

impl Subscriptions {
    /// NSLC → pinned (`true`) or unpinned (`false`).
    fn states(&self) -> BTreeMap<String, bool> {
        let mut out = BTreeMap::new();
        for n in &self.unpinned {
            out.insert(n.clone(), false);
        }
        for n in &self.pinned {
            out.insert(n.clone(), true);
        }
        out
    }

    fn from_states(states: BTreeMap<String, bool>) -> Self {
        let (pinned, unpinned): (Vec<_>, Vec<_>) = states.into_iter().partition(|(_, p)| *p);
        Subscriptions {
            pinned: pinned.into_iter().map(|(n, _)| n).collect(),
            unpinned: unpinned.into_iter().map(|(n, _)| n).collect(),
        }
    }
}

fn canonical_set(list: &[String]) -> Vec<String> {
    list.iter()
        .filter_map(|n| canonical_nslc(n))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl JsonDocument for Subscriptions {
    const NAME: &'static str = "subscriptions";
    const SCHEMA: u32 = 1;
    const MODES: &'static [ImportMode] =
        &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let m = merge_maps(local.states(), incoming.states());
        Merged {
            value: Subscriptions::from_states(m.value),
            counts: m.counts,
        }
    }

    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        SectionDiff::Keyed(diff_maps(&local.states(), &incoming.states()))
    }

    fn summary(&self) -> String {
        format!(
            "{} pinned, {} unpinned channels",
            self.pinned.len(),
            self.unpinned.len()
        )
    }
}

impl ConfigSection for Subscriptions {
    fn rules(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        for (field, list) in [("pinned", &self.pinned), ("unpinned", &self.unpinned)] {
            for (i, n) in list.iter().enumerate() {
                if canonical_nslc(n).is_none() {
                    out.push(invalid(
                        format!("{field}[{i}]"),
                        format!("{n:?} is not NET.STA.LOC.CHA"),
                    ));
                }
            }
        }
        let pinned: HashSet<String> = canonical_set(&self.pinned).into_iter().collect();
        for (i, n) in self.unpinned.iter().enumerate() {
            if canonical_nslc(n).is_some_and(|c| pinned.contains(&c)) {
                out.push(invalid(
                    format!("unpinned[{i}]"),
                    format!("{n} is also pinned; a channel is pinned or unpinned, not both"),
                ));
            }
        }
        out
    }

    fn normalize(&mut self) {
        self.pinned = canonical_set(&self.pinned);
        self.unpinned = canonical_set(&self.unpinned);
    }
}

// ---------------------------------------------------------------- stations

/// `stations.picker_mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickerMode {
    #[default]
    Map,
    List,
}

/// Station choices that outlive one window (format 4.5).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationsSettings {
    /// `<history source id>|<NET.STA>` keys.
    pub history_selection: Vec<String>,
    pub picker_mode: PickerMode,
    /// Reserved; kept as read.
    pub favourites: Vec<String>,
}

impl JsonDocument for StationsSettings {
    const NAME: &'static str = "stations";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        format!(
            "{} history stations, {} picker",
            self.history_selection.len(),
            enum_text(&self.picker_mode)
        )
    }
}

impl ConfigSection for StationsSettings {
    fn rules(&self) -> Vec<Problem> {
        self.history_selection
            .iter()
            .enumerate()
            .filter(|(_, key)| {
                !key.split_once('|')
                    .is_some_and(|(id, sta)| !id.is_empty() && valid_station_code(sta))
            })
            .map(|(i, key)| {
                invalid(
                    format!("history_selection[{i}]"),
                    format!("{key:?} is not <source id>|<NET.STA>"),
                )
            })
            .collect()
    }

    fn normalize(&mut self) {
        let mut seen = HashSet::new();
        self.history_selection.retain(|k| seen.insert(k.clone()));
    }

    fn resolve(&mut self, conn: &Connection) -> Result<Vec<Problem>, StoreError> {
        let sources = Stored::<SourcesSettings>::load(conn)?.value;
        let dropped = prune_history(&mut self.history_selection, &sources.sources);
        Ok(dropped_problems(&dropped))
    }
}

// ----------------------------------------------------------------- monitor

/// The `monitor` section: exactly the fields of [`MonitorSettings`], each
/// optional on read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorSection(pub MonitorSettings);

impl Serialize for MonitorSection {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for MonitorSection {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Value::Object(incoming) = Value::deserialize(d)? else {
            return Err(D::Error::custom("the monitor settings must be an object"));
        };
        let mut base = match serde_json::to_value(MonitorSettings::default()) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        base.extend(incoming);
        serde_json::from_value(Value::Object(base))
            .map(MonitorSection)
            .map_err(D::Error::custom)
    }
}

impl JsonDocument for MonitorSection {
    const NAME: &'static str = "monitor";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        let s = &self.0;
        format!(
            "every {} s over {} s, alert at M{}",
            s.step_s, s.window_s, s.notify_magnitude
        )
    }
}

impl ConfigSection for MonitorSection {
    fn rules(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        if let Err(message) = self.0.validate() {
            // The engine's message starts with the field name.
            let field = message.split_whitespace().next().unwrap_or_default();
            out.push(invalid(field, message.clone()));
        }
        for (i, code) in self.0.exclude.iter().enumerate() {
            if !valid_station_code(code.trim()) {
                out.push(invalid(
                    format!("exclude[{i}]"),
                    format!("{code:?} is not NET.STA"),
                ));
            }
        }
        out
    }

    fn normalize(&mut self) {
        let mut seen = HashSet::new();
        self.0.exclude = self
            .0
            .exclude
            .iter()
            .map(|c| c.trim().to_ascii_uppercase())
            .filter(|c| seen.insert(c.clone()))
            .collect();
    }
}

// ------------------------------------------------------------------ locate

/// Picking and location choices (format 4.7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocateSettings {
    /// One of [`PICK_METHODS`].
    pub method: String,
    /// A bundled velocity model id (see [`model_ids`]).
    pub model: String,
    pub station_terms: bool,
}

impl Default for LocateSettings {
    fn default() -> Self {
        LocateSettings {
            method: "phasenet".into(),
            model: "taiwan_h14_1d".into(),
            station_terms: true,
        }
    }
}

/// The bundled velocity model ids: the model file stems.
pub fn model_ids() -> Vec<&'static str> {
    BundledModel::ALL
        .iter()
        .map(|m| m.file_name().split('.').next().unwrap_or_default())
        .collect()
}

impl JsonDocument for LocateSettings {
    const NAME: &'static str = "locate";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        format!(
            "{}, {}, station terms {}",
            self.method,
            self.model,
            if self.station_terms { "on" } else { "off" }
        )
    }
}

impl ConfigSection for LocateSettings {
    fn rules(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        if !PICK_METHODS.contains(&self.method.as_str()) {
            out.push(invalid(
                "method",
                format!(
                    "{:?} is not a picker method this build knows ({})",
                    self.method,
                    PICK_METHODS.join(", ")
                ),
            ));
        }
        let models = model_ids();
        if !models.contains(&self.model.as_str()) {
            out.push(invalid(
                "model",
                format!(
                    "{:?} is not a bundled velocity model ({})",
                    self.model,
                    models.join(", ")
                ),
            ));
        }
        out
    }
}

// ----------------------------------------------------------------- display

/// `display.pick_display`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickDisplay {
    Current,
    #[default]
    All,
}

/// The spectrogram colormaps (`SPECTRO_PALETTES` in `fe/wave/spectro.ts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpectroPalette {
    #[default]
    Inferno,
    Swarm,
    Viridis,
    Magma,
    Plasma,
    Turbo,
    Grayscale,
}

/// `spectro_db.mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpectroDbMode {
    #[default]
    Auto,
    Manual,
}

/// A spectrogram colour range in dB (`SpectroDbRange`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpectroDb {
    pub mode: SpectroDbMode,
    pub min: f64,
    pub max: f64,
}

impl Default for SpectroDb {
    /// `DEFAULT_SPECTRO_DB` of the frontend.
    fn default() -> Self {
        SpectroDb {
            mode: SpectroDbMode::Auto,
            min: 0.0,
            max: 100.0,
        }
    }
}

fn spectro_db_rules(path: &str, db: &SpectroDb) -> Vec<Problem> {
    let mut out: Vec<Problem> = [("min", db.min), ("max", db.max)]
        .into_iter()
        .filter_map(|(f, v)| {
            check_range(
                &format!("{path}.{f}"),
                v,
                -SPECTRO_DB_LIMIT,
                SPECTRO_DB_LIMIT,
            )
        })
        .collect();
    if out.is_empty() && db.min >= db.max {
        out.push(invalid(
            path,
            format!("min must be below max, got {} and {}", db.min, db.max),
        ));
    }
    out
}

fn spectro_window_rule(path: &str, v: f64) -> Option<Problem> {
    check_range(path, v, MIN_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S)
}

/// Waveform and spectrogram display (format 4.8).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    pub pick_display: PickDisplay,
    /// `None` fits the rows to the view.
    pub row_height_px: Option<u32>,
    pub startup_span_s: f64,
    pub spectro_palette: SpectroPalette,
    pub spectro_db: SpectroDb,
    pub spectro_window_s: f64,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        DisplaySettings {
            pick_display: PickDisplay::default(),
            row_height_px: None,
            startup_span_s: 600.0,
            spectro_palette: SpectroPalette::default(),
            spectro_db: SpectroDb::default(),
            spectro_window_s: DEFAULT_SPECTRO_WINDOW_S,
        }
    }
}

impl JsonDocument for DisplaySettings {
    const NAME: &'static str = "display";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        format!(
            "{} picks, {} palette, {} s spectrogram window",
            enum_text(&self.pick_display),
            enum_text(&self.spectro_palette),
            self.spectro_window_s
        )
    }
}

impl ConfigSection for DisplaySettings {
    fn rules(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        if let Some(h) = self.row_height_px
            && !(ROW_HEIGHT_RANGE.0..=ROW_HEIGHT_RANGE.1).contains(&h)
        {
            out.push(invalid(
                "row_height_px",
                format!(
                    "must be null or between {} and {}, got {h}",
                    ROW_HEIGHT_RANGE.0, ROW_HEIGHT_RANGE.1
                ),
            ));
        }
        let span = self.startup_span_s;
        if !(span.is_finite() && span > 0.0 && span <= MAX_STARTUP_SPAN_S) {
            out.push(invalid(
                "startup_span_s",
                format!("must be above 0 and at most {MAX_STARTUP_SPAN_S}, got {span}"),
            ));
        }
        out.extend(spectro_db_rules("spectro_db", &self.spectro_db));
        out.extend(spectro_window_rule(
            "spectro_window_s",
            self.spectro_window_s,
        ));
        out
    }
}

// ----------------------------------------------------------- channel_prefs

/// Per-channel overrides of the display settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelPrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectro_db: Option<SpectroDb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectro_window_s: Option<f64>,
}

impl ChannelPrefs {
    pub fn is_empty(&self) -> bool {
        self.spectro_db.is_none() && self.spectro_window_s.is_none()
    }
}

/// The `channel_prefs` section (format 4.9).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelPrefsSettings {
    /// Keyed by stored NSLC text.
    pub channels: BTreeMap<String, ChannelPrefs>,
}

impl JsonDocument for ChannelPrefsSettings {
    const NAME: &'static str = "channel_prefs";
    const SCHEMA: u32 = 1;
    const MODES: &'static [ImportMode] =
        &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let m = merge_maps(local.channels, incoming.channels);
        Merged {
            value: ChannelPrefsSettings { channels: m.value },
            counts: m.counts,
        }
    }

    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        SectionDiff::Keyed(diff_maps(&local.channels, &incoming.channels))
    }

    fn summary(&self) -> String {
        format!("{} channels", self.channels.len())
    }
}

impl ConfigSection for ChannelPrefsSettings {
    fn check_raw(data: &Map<String, Value>) -> Vec<Problem> {
        let Some(channels) = data.get("channels") else {
            return Vec::new();
        };
        let Some(channels) = channels.as_object() else {
            return vec![invalid("channels", "must be an object")];
        };
        let mut out = Vec::new();
        let mut seen: BTreeMap<String, &str> = BTreeMap::new();
        for (key, entry) in channels {
            let at = format!("channels[{key:?}]");
            let Some(canonical) = canonical_nslc(key) else {
                out.push(invalid(at, format!("{key:?} is not NET.STA.LOC.CHA")));
                continue;
            };
            if let Some(first) = seen.insert(canonical.clone(), key.as_str()) {
                out.push(
                    Problem::new(
                        ProblemCode::DuplicateKey,
                        format!("{key:?} and {first:?} are the same channel ({canonical})"),
                    )
                    .at(at.clone()),
                );
            }
            let Some(m) = entry.as_object() else {
                out.push(invalid(at, "must be an object"));
                continue;
            };
            if m.get("spectro_db")
                .is_some_and(|v| !(v.is_null() || v.is_object()))
            {
                out.push(invalid(
                    format!("{at}.spectro_db"),
                    "must be an object or null",
                ));
            }
            if m.get("spectro_window_s")
                .is_some_and(|v| !(v.is_null() || v.is_number()))
            {
                out.push(invalid(
                    format!("{at}.spectro_window_s"),
                    "must be a number or null",
                ));
            }
        }
        out
    }

    fn rules(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        for (key, prefs) in &self.channels {
            let at = format!("channels[{key:?}]");
            if let Some(db) = &prefs.spectro_db {
                out.extend(spectro_db_rules(&format!("{at}.spectro_db"), db));
            }
            if let Some(w) = prefs.spectro_window_s {
                out.extend(spectro_window_rule(&format!("{at}.spectro_window_s"), w));
            }
        }
        out
    }

    fn normalize(&mut self) {
        self.channels = std::mem::take(&mut self.channels)
            .into_iter()
            .filter(|(_, p)| !p.is_empty())
            .filter_map(|(k, p)| canonical_nslc(&k).map(|k| (k, p)))
            .collect();
    }
}

// --------------------------------------------------------------------- map

/// `map.base`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapBase {
    #[default]
    Standard,
    Terrain,
    Streets,
}

/// The base map and layer toggles (format 4.10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapSettings {
    pub base: MapBase,
    pub show_catalog: bool,
    pub show_labels: bool,
    pub show_circles: bool,
}

impl Default for MapSettings {
    fn default() -> Self {
        MapSettings {
            base: MapBase::Standard,
            show_catalog: true,
            show_labels: true,
            show_circles: true,
        }
    }
}

impl JsonDocument for MapSettings {
    const NAME: &'static str = "map";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        format!("{} base map", enum_text(&self.base))
    }
}

impl ConfigSection for MapSettings {}

// ------------------------------------------------------- app-validated

fn app_size_rule(data: &Map<String, Value>) -> Vec<Problem> {
    let size = json_size(&Value::Object(data.clone()));
    if size > APP_SECTION_MAX_BYTES {
        vec![Problem::new(
            ProblemCode::InvalidValue,
            format!("is {size} bytes; the limit is {APP_SECTION_MAX_BYTES}"),
        )]
    } else {
        Vec::new()
    }
}

/// Shortcut overrides (format 4.11). App-validated: the engine only checks
/// the size; the app drops unknown ids and invalid combinations on load.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KeybindingsSettings {
    /// Binding id → `{key, mod?, shift?, alt?}`.
    pub overrides: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for KeybindingsSettings {
    /// Lenient: anything but an object under `overrides` reads as no overrides.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Value::Object(m) = Value::deserialize(d)? else {
            return Err(D::Error::custom("the keybindings must be an object"));
        };
        let overrides = match m.get("overrides") {
            Some(Value::Object(o)) => o.clone().into_iter().collect(),
            _ => BTreeMap::new(),
        };
        Ok(KeybindingsSettings { overrides })
    }
}

impl JsonDocument for KeybindingsSettings {
    const NAME: &'static str = "keybindings";
    const SCHEMA: u32 = 1;
    const MODES: &'static [ImportMode] =
        &[ImportMode::Merge, ImportMode::Overwrite, ImportMode::Skip];

    fn merge(local: Self, incoming: Self) -> Merged<Self> {
        let m = merge_maps(local.overrides, incoming.overrides);
        Merged {
            value: KeybindingsSettings { overrides: m.value },
            counts: m.counts,
        }
    }

    fn diff(local: &Self, incoming: &Self) -> SectionDiff {
        SectionDiff::Keyed(diff_maps(&local.overrides, &incoming.overrides))
    }

    fn summary(&self) -> String {
        format!("{} shortcut overrides", self.overrides.len())
    }
}

impl ConfigSection for KeybindingsSettings {
    fn check_raw(data: &Map<String, Value>) -> Vec<Problem> {
        app_size_rule(data)
    }
}

/// The main window's layout and channel list (format 4.12): an opaque object
/// the app validates field by field when it loads it.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceDoc(pub Map<String, Value>);

impl Default for WorkspaceDoc {
    /// `defaultWorkspace()`'s persisted fields, in snake_case.
    fn default() -> Self {
        let rows: Vec<Value> = crate::taiwan_bhz()
            .iter()
            .map(|n| json!({ "nslc": n.to_string(), "kind": "wave" }))
            .collect();
        WorkspaceDoc(into_object(json!({
            "rows": rows,
            "live_span_s": 600,
            "filter": { "kind": "none" },
            "last_filter": { "kind": "bandpass", "low_hz": 1, "high_hz": 10 },
            "left": { "tab": "map", "collapsed": false },
            "event_panel": {
                "tab": "locate",
                "collapsed": false,
                "open": { "events": true, "picks": true, "locate": true, "magnitude": true },
            },
            "heli": {
                "nslc": null, "follow": true, "line_s": 900, "span_h": 12,
                "filter": { "kind": "none" }, "kind": "wave",
            },
            "auto_seen": {},
        })))
    }
}

impl Serialize for WorkspaceDoc {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for WorkspaceDoc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Map::deserialize(d).map(WorkspaceDoc)
    }
}

impl JsonDocument for WorkspaceDoc {
    const NAME: &'static str = "workspace";
    const SCHEMA: u32 = 1;

    fn summary(&self) -> String {
        let rows = self
            .0
            .get("rows")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        format!("{rows} rows")
    }
}

impl ConfigSection for WorkspaceDoc {
    fn check_raw(data: &Map<String, Value>) -> Vec<Problem> {
        app_size_rule(data)
    }
}

// ------------------------------------------------------------------ window

/// One window's geometry, as `window-state.json` stores it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

/// Window geometry per label (format 4.13). Not exported by default; applies
/// at the next launch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub windows: BTreeMap<String, WindowBounds>,
}

impl JsonDocument for WindowSettings {
    const NAME: &'static str = "window";
    const SCHEMA: u32 = 1;
    const DEFAULT_EXPORT: bool = false;

    fn summary(&self) -> String {
        format!("{} windows", self.windows.len())
    }
}

impl ConfigSection for WindowSettings {
    fn check_raw(data: &Map<String, Value>) -> Vec<Problem> {
        let Some(windows) = data.get("windows") else {
            return Vec::new();
        };
        let Some(windows) = windows.as_object() else {
            return vec![invalid("windows", "must be an object")];
        };
        let mut out = Vec::new();
        for (label, b) in windows {
            let at = |f: &str| format!("windows[{label:?}].{f}");
            let Some(m) = b.as_object() else {
                out.push(invalid(format!("windows[{label:?}]"), "must be an object"));
                continue;
            };
            for f in ["x", "y"] {
                if m.get(f)
                    .and_then(Value::as_i64)
                    .is_none_or(|v| i32::try_from(v).is_err())
                {
                    out.push(invalid(at(f), "must be an integer"));
                }
            }
            for f in ["width", "height"] {
                if !m
                    .get(f)
                    .and_then(Value::as_u64)
                    .is_some_and(|v| v > 0 && u32::try_from(v).is_ok())
                {
                    out.push(invalid(at(f), "must be a positive integer"));
                }
            }
            if m.get("maximized").is_some_and(|v| !v.is_boolean()) {
                out.push(invalid(at("maximized"), "must be true or false"));
            }
        }
        out
    }

    fn notes(local: &Self, incoming: &Self) -> Vec<Problem> {
        if local == incoming {
            return Vec::new();
        }
        vec![Problem::new(
            ProblemCode::AppliesOnRestart,
            "window positions change at the next launch",
        )]
    }
}

// ---------------------------------------------------------------- registry

static GENERAL: ConfigCodec<GeneralSettings> = ConfigCodec::new();
static TIME: ConfigCodec<TimeSettings> = ConfigCodec::new();
static SOURCES: ConfigCodec<SourcesSettings> = ConfigCodec::new();
static SUBSCRIPTIONS: ConfigCodec<Subscriptions> = ConfigCodec::new();
static STATIONS: ConfigCodec<StationsSettings> = ConfigCodec::new();
static MONITOR: ConfigCodec<MonitorSection> = ConfigCodec::new();
static LOCATE: ConfigCodec<LocateSettings> = ConfigCodec::new();
static DISPLAY: ConfigCodec<DisplaySettings> = ConfigCodec::new();
static CHANNEL_PREFS: ConfigCodec<ChannelPrefsSettings> = ConfigCodec::new();
static MAP: ConfigCodec<MapSettings> = ConfigCodec::new();
static KEYBINDINGS: ConfigCodec<KeybindingsSettings> = ConfigCodec::new();
static WORKSPACE: ConfigCodec<WorkspaceDoc> = ConfigCodec::new();
static WINDOW: ConfigCodec<WindowSettings> = ConfigCodec::new();

/// Every settings section's codec except `responses`, in import order.
pub fn codecs() -> Vec<&'static dyn SectionCodec> {
    vec![
        &GENERAL,
        &TIME,
        &SOURCES,
        &SUBSCRIPTIONS,
        &STATIONS,
        &MONITOR,
        &LOCATE,
        &DISPLAY,
        &CHANNEL_PREFS,
        &MAP,
        &KEYBINDINGS,
        &WORKSPACE,
        &WINDOW,
    ]
}

/// The backup's codec registry (docs/STATE.md P19): every section of
/// [`codecs`], then `responses` ([`crate::responses::RESPONSES_CODEC`]), in
/// import order. Settings archives are written and read with this list.
pub fn backup_codecs() -> Vec<&'static dyn SectionCodec> {
    let mut all = codecs();
    all.push(&crate::responses::RESPONSES_CODEC);
    all
}

/// Every section's default data, as `defaults-v1.json` pins it.
pub fn default_sections() -> BTreeMap<&'static str, Value> {
    fn doc<T: ConfigSection>() -> (&'static str, Value) {
        (
            T::NAME,
            serde_json::to_value(T::default()).unwrap_or(Value::Null),
        )
    }
    [
        doc::<GeneralSettings>(),
        doc::<TimeSettings>(),
        doc::<SourcesSettings>(),
        doc::<Subscriptions>(),
        doc::<StationsSettings>(),
        doc::<MonitorSection>(),
        doc::<LocateSettings>(),
        doc::<DisplaySettings>(),
        doc::<ChannelPrefsSettings>(),
        doc::<MapSettings>(),
        doc::<KeybindingsSettings>(),
        doc::<WorkspaceDoc>(),
        doc::<WindowSettings>(),
    ]
    .into_iter()
    .collect()
}

// -------------------------------------------------------------------- view

/// The monitor ranges the engine accepts, `[min, max]`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonitorLimits {
    pub step_s: [f64; 2],
    pub window_s: [f64; 2],
    pub notify_magnitude: [f64; 2],
}

/// `ConfigView.limits`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConfigLimits {
    pub monitor: MonitorLimits,
}

impl Default for ConfigLimits {
    fn default() -> Self {
        ConfigLimits {
            monitor: MonitorLimits {
                step_s: [MONITOR_STEP_RANGE.0, MONITOR_STEP_RANGE.1],
                window_s: [MONITOR_WINDOW_RANGE.0, MONITOR_WINDOW_RANGE.1],
                notify_magnitude: [MONITOR_MAGNITUDE_RANGE.0, MONITOR_MAGNITUDE_RANGE.1],
            },
        }
    }
}

/// What every window sees of the settings (docs/STATE.md 3.5, `config`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConfigView {
    /// `meta.revision`; mirrors drop older views.
    pub revision: u64,
    /// `settings.revision` of each stored section.
    pub section_revisions: BTreeMap<String, u64>,
    /// Sections not imported from `localStorage` yet.
    pub legacy_pending: Vec<String>,
    /// The store is a file on disk. False for an in-memory store (the check
    /// modes, or a `quakeneko.db` that failed to open): an import there is
    /// lost at exit, so the page keeps its old `localStorage` keys (C7).
    pub store_durable: bool,
    /// Sections written by a newer build: shown with defaults, never written.
    pub read_only_sections: Vec<String>,
    pub general: GeneralSettings,
    pub time: TimeSettings,
    #[serde(with = "source_list")]
    pub sources: Vec<DataSourceConfig>,
    pub builtin_ids: Vec<String>,
    /// The enabled sources' signature differs from the last applied one.
    pub needs_apply: bool,
    pub history_sources: Vec<HistorySourceOption>,
    pub subscriptions: Subscriptions,
    pub stations: StationsSettings,
    pub monitor: MonitorSettings,
    pub locate: LocateSettings,
    pub display: DisplaySettings,
    pub channel_prefs: BTreeMap<String, ChannelPrefs>,
    pub map: MapSettings,
    pub keybindings: KeybindingsSettings,
    /// Only with `get{include: ["workspace"]}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Value>,
    pub limits: ConfigLimits,
}

// ---------------------------------------------------------------- commands

/// What `get` may add to the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewPart {
    Workspace,
}

/// One section of an `import_legacy`, in the section's shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LegacySection {
    pub section: String,
    pub data: Value,
}

/// `config_command{cmd}` (docs/STATE.md 3.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigCommand {
    Get {
        #[serde(default)]
        include: Vec<ViewPart>,
    },
    ImportLegacy {
        sections: Vec<LegacySection>,
    },
    /// Merge `patch` shallowly into one section, then validate.
    Set {
        section: String,
        patch: Map<String, Value>,
    },
    /// Set (a value) or clear (`null`) one override; a missing field is
    /// left as it is.
    ChannelPrefsSet {
        nslc: String,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        spectro_db: Option<Option<SpectroDb>>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        spectro_window_s: Option<Option<f64>>,
    },
    /// Add a source, or replace the one with the same id in its place.
    SourceUpsert {
        source: Value,
    },
    /// Refuses built-ins; prunes history keys.
    SourceRemove {
        id: String,
    },
    /// Move before `before` (`None`: last).
    SourceMove {
        id: String,
        before: Option<String>,
    },
    /// Runtime commands, handled by the live engine (P9).
    SourcesApply,
    SourceConnect {
        id: String,
    },
    SourceDisconnect {
        id: String,
    },
    SourcesConnectAll,
    SourcesDisconnectAll,
    SourceRefreshFdsn {
        id: String,
    },
    ClearCaches,
}

/// `Some(None)` for an explicit `null`, `None` for a missing field.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Why a settings command changed nothing.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The new value breaks the section's rules.
    #[error("invalid settings: {}", describe(.0))]
    Invalid(Vec<Problem>),
    #[error("there is no settings section {0:?}")]
    UnknownSection(String),
    /// The section has its own writer.
    #[error("section {section:?} cannot be changed with set; use {writer}")]
    NotSettable {
        section: String,
        writer: &'static str,
    },
    #[error("source {0:?} is built in and cannot be removed")]
    BuiltinSource(String),
    #[error("there is no source {0:?}")]
    NoSuchSource(String),
    /// A runtime command, which the live engine handles.
    #[error("{0} is handled by the live engine, not by the settings store")]
    Runtime(&'static str),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The result of [`ConfigStore::import_legacy`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LegacyReport {
    /// Sections written now.
    pub imported: Vec<String>,
    /// Sections imported before; their data was ignored.
    pub ignored: Vec<String>,
    /// Refused sections (they stay pending) and warnings.
    pub problems: Vec<Problem>,
    pub view: ConfigView,
}

// ------------------------------------------------------------------ store

/// The settings owner: typed, validated sections over `qn_store::Store`,
/// and the only writer of `settings`.
#[derive(Clone, Debug)]
pub struct ConfigStore {
    store: Store,
}

impl ConfigStore {
    pub fn new(store: Store) -> ConfigStore {
        ConfigStore { store }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Every store change from now on (settings, tables, other processes).
    pub fn subscribe(&self) -> Receiver<StoreChange> {
        self.store.subscribe()
    }

    /// The view, without the workspace.
    pub fn view(&self) -> Result<ConfigView, StoreError> {
        self.view_with(false)
    }

    /// The view, with the workspace when asked.
    pub fn view_with(&self, workspace: bool) -> Result<ConfigView, StoreError> {
        let durable = self.store.path().is_some();
        self.store.read(|conn| {
            let snapshot = conn.unchecked_transaction()?;
            build_view(&snapshot, workspace, durable)
        })
    }

    /// Run one settings command and return the new view. Runtime source
    /// commands are refused with [`ConfigError::Runtime`].
    pub fn apply(&self, cmd: ConfigCommand) -> Result<ConfigView, ConfigError> {
        match cmd {
            ConfigCommand::Get { include } => {
                Ok(self.view_with(include.contains(&ViewPart::Workspace))?)
            }
            ConfigCommand::ImportLegacy { sections } => Ok(self.import_legacy(sections)?.view),
            ConfigCommand::Set { section, patch } => {
                self.set(&section, patch)?;
                Ok(self.view()?)
            }
            ConfigCommand::ChannelPrefsSet {
                nslc,
                spectro_db,
                spectro_window_s,
            } => {
                self.channel_prefs_set(&nslc, spectro_db, spectro_window_s)?;
                Ok(self.view()?)
            }
            ConfigCommand::SourceUpsert { source } => {
                self.source_upsert(source)?;
                Ok(self.view()?)
            }
            ConfigCommand::SourceRemove { id } => {
                self.source_remove(&id)?;
                Ok(self.view()?)
            }
            ConfigCommand::SourceMove { id, before } => {
                self.source_move(&id, before.as_deref())?;
                Ok(self.view()?)
            }
            ConfigCommand::ClearCaches => {
                self.store.clear_caches()?;
                Ok(self.view()?)
            }
            ConfigCommand::SourcesApply => Err(ConfigError::Runtime("sources_apply")),
            ConfigCommand::SourceConnect { .. } => Err(ConfigError::Runtime("source_connect")),
            ConfigCommand::SourceDisconnect { .. } => {
                Err(ConfigError::Runtime("source_disconnect"))
            }
            ConfigCommand::SourcesConnectAll => Err(ConfigError::Runtime("sources_connect_all")),
            ConfigCommand::SourcesDisconnectAll => {
                Err(ConfigError::Runtime("sources_disconnect_all"))
            }
            ConfigCommand::SourceRefreshFdsn { .. } => {
                Err(ConfigError::Runtime("source_refresh_fdsn"))
            }
        }
    }

    fn set(&self, section: &str, patch: Map<String, Value>) -> Result<(), ConfigError> {
        match section {
            "general" => self.set_typed::<GeneralSettings>(patch),
            "time" => self.set_typed::<TimeSettings>(patch),
            "stations" => self.set_typed::<StationsSettings>(patch),
            "locate" => self.set_typed::<LocateSettings>(patch),
            "display" => self.set_typed::<DisplaySettings>(patch),
            "map" => self.set_typed::<MapSettings>(patch),
            "keybindings" => self.set_typed::<KeybindingsSettings>(patch),
            "workspace" => self.set_typed::<WorkspaceDoc>(patch),
            "sources" | "subscriptions" | "monitor" | "channel_prefs" | "window" | "responses" => {
                Err(ConfigError::NotSettable {
                    section: section.to_owned(),
                    writer: match section {
                        "sources" => "source_upsert, source_remove or source_move",
                        "subscriptions" => "subscribe_channels / unsubscribe_channels",
                        "monitor" => "monitor_command{monitor_configure}",
                        "channel_prefs" => "channel_prefs_set",
                        "window" => "the window state of the desktop shell",
                        _ => "the response commands",
                    },
                })
            }
            other => Err(ConfigError::UnknownSection(other.to_owned())),
        }
    }

    fn set_typed<T: ConfigSection>(&self, patch: Map<String, Value>) -> Result<(), ConfigError> {
        self.store.write(|tx| {
            let mut doc = Stored::<T>::writable(tx)?.document()?;
            doc.extend(patch);
            write_whole::<T>(tx, doc).map(|_| ())
        })
    }

    /// Store validated monitor settings (`monitor_configure`).
    pub fn set_monitor(&self, settings: MonitorSettings) -> Result<ConfigView, ConfigError> {
        self.store
            .write(|tx| write_value(tx, MonitorSection(settings)).map(|_| ()))?;
        Ok(self.view()?)
    }

    fn channel_prefs_set(
        &self,
        nslc: &str,
        spectro_db: Option<Option<SpectroDb>>,
        spectro_window_s: Option<Option<f64>>,
    ) -> Result<(), ConfigError> {
        let key = canonical_nslc(nslc).ok_or_else(|| {
            ConfigError::Invalid(vec![
                invalid("nslc", format!("{nslc:?} is not NET.STA.LOC.CHA"))
                    .with_section(ChannelPrefsSettings::NAME),
            ])
        })?;
        self.store.write(|tx| {
            let mut value = Stored::<ChannelPrefsSettings>::writable(tx)?.value;
            let mut entry = value.channels.remove(&key).unwrap_or_default();
            if let Some(db) = spectro_db {
                entry.spectro_db = db;
            }
            if let Some(w) = spectro_window_s {
                entry.spectro_window_s = w;
            }
            if !entry.is_empty() {
                value.channels.insert(key.clone(), entry);
            }
            write_value(tx, value).map(|_| ())
        })
    }

    fn source_upsert(&self, raw: Value) -> Result<(), ConfigError> {
        let source = source_from_doc(raw).map_err(|e| {
            ConfigError::Invalid(vec![
                invalid("source", e).with_section(SourcesSettings::NAME),
            ])
        })?;
        let problems = tag(source_rules("source", &source), SourcesSettings::NAME);
        if blocking(&problems) {
            return Err(ConfigError::Invalid(problems));
        }
        self.store.write(|tx| {
            let mut value = Stored::<SourcesSettings>::writable(tx)?.value;
            match value.sources.iter_mut().find(|s| s.id == source.id) {
                Some(slot) => *slot = source.clone(),
                None => value.sources.push(source.clone()),
            }
            write_value(tx, value).map(|_| ())
        })
    }

    fn source_remove(&self, id: &str) -> Result<(), ConfigError> {
        if is_builtin_source(id) {
            return Err(ConfigError::BuiltinSource(id.to_owned()));
        }
        self.store.write(|tx| {
            let mut value = Stored::<SourcesSettings>::writable(tx)?.value;
            let before = value.sources.len();
            value.sources.retain(|s| s.id != id);
            if value.sources.len() == before {
                return Err(ConfigError::NoSuchSource(id.to_owned()));
            }
            write_value(tx, value).map(|_| ())
        })
    }

    fn source_move(&self, id: &str, before: Option<&str>) -> Result<(), ConfigError> {
        self.store.write(|tx| {
            let mut value = Stored::<SourcesSettings>::writable(tx)?.value;
            let from = value
                .sources
                .iter()
                .position(|s| s.id == id)
                .ok_or_else(|| ConfigError::NoSuchSource(id.to_owned()))?;
            if before == Some(id) {
                return Ok(());
            }
            let moved = value.sources.remove(from);
            let to = match before {
                None => value.sources.len(),
                Some(b) => value
                    .sources
                    .iter()
                    .position(|s| s.id == b)
                    .ok_or_else(|| ConfigError::NoSuchSource(b.to_owned()))?,
            };
            value.sources.insert(to, moved);
            write_value(tx, value).map(|_| ())
        })
    }

    /// Import legacy sections from the page (docs/STATE.md 3.4). The first
    /// import of each section wins: one already imported is ignored. A section
    /// that fails validation is refused and stays pending. Sections are
    /// written in codec order, in one write.
    pub fn import_legacy(&self, sections: Vec<LegacySection>) -> Result<LegacyReport, ConfigError> {
        let mut by_name: BTreeMap<String, Value> = BTreeMap::new();
        let mut problems = Vec::new();
        for s in sections {
            if !LEGACY_SECTIONS.contains(&s.section.as_str()) {
                problems.push(
                    Problem::new(
                        ProblemCode::UnknownSection,
                        "not a section that is imported from localStorage",
                    )
                    .with_section(&s.section),
                );
                continue;
            }
            by_name.entry(s.section).or_insert(s.data);
        }
        let (imported, ignored, more) = self.store.write(|tx| {
            let mut imported = Vec::new();
            let mut ignored = Vec::new();
            let mut problems = Vec::new();
            for name in LEGACY_SECTIONS {
                let Some(data) = by_name.get(name) else {
                    continue;
                };
                let key = format!("{LEGACY_META_PREFIX}{name}");
                if read_meta(tx, &key)?.is_some() {
                    ignored.push(name.to_owned());
                    continue;
                }
                let Value::Object(data) = data.clone() else {
                    problems.push(
                        Problem::new(ProblemCode::InvalidSection, "data must be an object")
                            .with_section(name),
                    );
                    continue;
                };
                match write_legacy(tx, name, data) {
                    Ok(warnings) => {
                        problems.extend(warnings);
                        let revision = tx.revision().to_string();
                        tx.set_meta(&key, &revision)?;
                        imported.push(name.to_owned());
                    }
                    Err(ConfigError::Invalid(p)) => problems.extend(p),
                    Err(e) => return Err(e),
                }
            }
            Ok::<_, ConfigError>((imported, ignored, problems))
        })?;
        problems.extend(more);
        Ok(LegacyReport {
            imported,
            ignored,
            problems,
            view: self.view()?,
        })
    }

    /// True once the page has imported `section` from its `localStorage`
    /// (docs/STATE.md 3.4). The live engine's startup steps wait for it.
    pub fn legacy_imported(&self, section: &str) -> Result<bool, StoreError> {
        self.store
            .read(|conn| Ok(read_meta(conn, &format!("{LEGACY_META_PREFIX}{section}"))?.is_some()))
    }

    /// Record the signature of the sources the live engine connected
    /// (`sources::active_signature`), so `needs_apply` clears.
    pub fn record_applied(&self, signature: &str) -> Result<ConfigView, StoreError> {
        self.store.write(|tx| {
            tx.set_meta(APPLIED_SIGNATURE_META, signature)?;
            // The sources part of the view changed.
            tx.touch_section(SourcesSettings::NAME);
            Ok::<_, StoreError>(())
        })?;
        self.view()
    }

    /// The `subscriptions` section alone, without building the whole view:
    /// the live engine reads it when it starts and on each discovery.
    pub fn subscriptions(&self) -> Result<Subscriptions, StoreError> {
        self.store
            .read(|conn| Ok(Stored::<Subscriptions>::load(conn)?.value))
    }

    /// The `general` section alone: the desktop shell reads
    /// `run_in_background` and `hardware_acceleration` from it (P17).
    pub fn general(&self) -> Result<GeneralSettings, StoreError> {
        self.store
            .read(|conn| Ok(Stored::<GeneralSettings>::load(conn)?.value))
    }

    /// The `window` section: the window geometry the desktop shell restores
    /// (format 4.13, P17). It is left out of the view.
    pub fn window(&self) -> Result<WindowSettings, StoreError> {
        self.store
            .read(|conn| Ok(Stored::<WindowSettings>::load(conn)?.value))
    }

    /// Store the geometry of each window in `windows`, keeping the stored
    /// geometry of every other label. The desktop shell is the only writer
    /// of `window` (P17). Nothing is written when each label already holds
    /// its bounds; returns whether it wrote.
    pub fn save_windows(
        &self,
        windows: &BTreeMap<String, WindowBounds>,
    ) -> Result<bool, ConfigError> {
        let stored = self.window()?;
        if windows
            .iter()
            .all(|(label, b)| stored.windows.get(label) == Some(b))
        {
            return Ok(false);
        }
        self.store.write(|tx| {
            let mut value = Stored::<WindowSettings>::writable(tx)?.value;
            value
                .windows
                .extend(windows.iter().map(|(k, b)| (k.clone(), b.clone())));
            write_value(tx, value).map(|_| ())
        })?;
        Ok(true)
    }

    /// The one-time import of an old settings file of the desktop shell
    /// (docs/STATE.md 3.4, P17): `edit` changes section `T`, and
    /// `meta.migrated.<file>` = `note` records the import, in one write. The
    /// section's rules apply; a refused value writes nothing. `Ok(false)`,
    /// with nothing written, when `file` was imported before.
    pub fn import_file<T: ConfigSection>(
        &self,
        file: &str,
        note: &str,
        edit: impl FnOnce(&mut T),
    ) -> Result<bool, ConfigError> {
        if self.store.migrated(file)?.is_some() {
            return Ok(false);
        }
        self.store.write(|tx| {
            // Again under the writer lock: another process may have
            // imported it since.
            if read_meta(tx, &qn_store::migrated_key(file))?.is_some() {
                return Ok(false);
            }
            let mut value = Stored::<T>::writable(tx)?.value;
            edit(&mut value);
            write_value(tx, value)?;
            tx.mark_migrated(file, note)?;
            Ok(true)
        })
    }

    /// Pin channels: subscribed across restarts, and no longer unpinned.
    /// Pinning channels that are all pinned already writes nothing.
    pub fn pin(&self, nslcs: &[String]) -> Result<ConfigView, ConfigError> {
        self.edit_subscriptions(nslcs, true)
    }

    /// Unpin channels: never subscribed by discovery, and no longer pinned.
    /// Unpinning channels that are all unpinned already writes nothing.
    pub fn unpin(&self, nslcs: &[String]) -> Result<ConfigView, ConfigError> {
        self.edit_subscriptions(nslcs, false)
    }

    fn edit_subscriptions(&self, nslcs: &[String], pin: bool) -> Result<ConfigView, ConfigError> {
        let mut keys = Vec::with_capacity(nslcs.len());
        let mut problems = Vec::new();
        for (i, n) in nslcs.iter().enumerate() {
            match canonical_nslc(n) {
                Some(k) => keys.push(k),
                None => problems.push(
                    invalid(
                        format!("nslcs[{i}]"),
                        format!("{n:?} is not NET.STA.LOC.CHA"),
                    )
                    .with_section(Subscriptions::NAME),
                ),
            }
        }
        if !problems.is_empty() {
            return Err(ConfigError::Invalid(problems));
        }
        // A write always takes a new revision and notifies every window, so
        // an edit that changes nothing (subscribing a pinned channel again)
        // is not written.
        let states = self.subscriptions()?.states();
        if keys.iter().all(|k| states.get(k) == Some(&pin)) {
            return Ok(self.view()?);
        }
        self.store.write(|tx| {
            let mut states = Stored::<Subscriptions>::writable(tx)?.value.states();
            for k in keys {
                states.insert(k, pin);
            }
            write_value(tx, Subscriptions::from_states(states)).map(|_| ())
        })?;
        Ok(self.view()?)
    }
}

fn write_legacy(
    tx: &mut WriteTx<'_>,
    name: &str,
    data: Map<String, Value>,
) -> Result<Vec<Problem>, ConfigError> {
    fn w<T: ConfigSection>(
        tx: &mut WriteTx<'_>,
        data: Map<String, Value>,
    ) -> Result<Vec<Problem>, ConfigError> {
        write_whole::<T>(tx, data).map(|(_, warnings)| warnings)
    }
    match name {
        "general" => {
            // Since P17 the desktop shell writes `hardware_acceleration` (the
            // one-time import of `app-prefs.json`, and the Settings toggle)
            // before the page imports `general`. The stored value is the
            // user's latest choice; the page's `localStorage` copy is only a
            // mirror of it (docs/STATE.md 3.4).
            let mut data = data;
            let stored = Stored::<GeneralSettings>::load(tx)?;
            if stored.revision.is_some() && stored.newer.is_none() {
                data.insert(
                    "hardware_acceleration".into(),
                    Value::Bool(stored.value.hardware_acceleration),
                );
            }
            w::<GeneralSettings>(tx, data)
        }
        "time" => w::<TimeSettings>(tx, data),
        "sources" => w::<SourcesSettings>(tx, data),
        "subscriptions" => w::<Subscriptions>(tx, data),
        "stations" => w::<StationsSettings>(tx, data),
        "monitor" => w::<MonitorSection>(tx, data),
        "locate" => w::<LocateSettings>(tx, data),
        "display" => w::<DisplaySettings>(tx, data),
        "channel_prefs" => w::<ChannelPrefsSettings>(tx, data),
        "map" => w::<MapSettings>(tx, data),
        "keybindings" => w::<KeybindingsSettings>(tx, data),
        "workspace" => w::<WorkspaceDoc>(tx, data),
        other => Err(ConfigError::UnknownSection(other.to_owned())),
    }
}

fn build_view(
    conn: &Connection,
    workspace: bool,
    store_durable: bool,
) -> Result<ConfigView, StoreError> {
    let mut section_revisions = BTreeMap::new();
    let mut read_only = Vec::new();
    fn get<T: ConfigSection>(
        conn: &Connection,
        revisions: &mut BTreeMap<String, u64>,
        read_only: &mut Vec<String>,
    ) -> Result<T, StoreError> {
        let stored = Stored::<T>::load(conn)?;
        if let Some(r) = stored.revision {
            revisions.insert(T::NAME.to_owned(), r);
        }
        if stored.newer.is_some() {
            read_only.push(T::NAME.to_owned());
        }
        Ok(stored.value)
    }
    let general = get::<GeneralSettings>(conn, &mut section_revisions, &mut read_only)?;
    let time = get::<TimeSettings>(conn, &mut section_revisions, &mut read_only)?;
    let sources = get::<SourcesSettings>(conn, &mut section_revisions, &mut read_only)?.sources;
    let subscriptions = get::<Subscriptions>(conn, &mut section_revisions, &mut read_only)?;
    let stations = get::<StationsSettings>(conn, &mut section_revisions, &mut read_only)?;
    let monitor = get::<MonitorSection>(conn, &mut section_revisions, &mut read_only)?.0;
    let locate = get::<LocateSettings>(conn, &mut section_revisions, &mut read_only)?;
    let display = get::<DisplaySettings>(conn, &mut section_revisions, &mut read_only)?;
    let channel_prefs =
        get::<ChannelPrefsSettings>(conn, &mut section_revisions, &mut read_only)?.channels;
    let map = get::<MapSettings>(conn, &mut section_revisions, &mut read_only)?;
    let keybindings = get::<KeybindingsSettings>(conn, &mut section_revisions, &mut read_only)?;
    let workspace_doc = get::<WorkspaceDoc>(conn, &mut section_revisions, &mut read_only)?;
    get::<WindowSettings>(conn, &mut section_revisions, &mut read_only)?;
    let mut legacy_pending = Vec::new();
    for name in LEGACY_SECTIONS {
        if read_meta(conn, &format!("{LEGACY_META_PREFIX}{name}"))?.is_none() {
            legacy_pending.push(name.to_owned());
        }
    }
    let needs_apply = read_meta(conn, APPLIED_SIGNATURE_META)?
        .is_some_and(|applied| applied != active_signature(&sources));
    Ok(ConfigView {
        revision: read_revision(conn)?,
        section_revisions,
        legacy_pending,
        store_durable,
        read_only_sections: read_only,
        general,
        time,
        history_sources: history_sources(&sources),
        builtin_ids: BUILTIN_SOURCE_IDS.iter().map(|s| (*s).to_owned()).collect(),
        needs_apply,
        sources,
        subscriptions,
        stations,
        monitor,
        locate,
        display,
        channel_prefs,
        map,
        keybindings,
        workspace: workspace.then_some(Value::Object(workspace_doc.0)),
        limits: ConfigLimits::default(),
    })
}

// ------------------------------------------------------------------ legacy

/// The old `localStorage` values → section data (docs/STATE.md 3.4).
///
/// A port of the page's readers (`readSources`, `readSavedSubscriptions`,
/// `readMonitorSettings` with its v1–v3 migration, `readNtpHost`, the history
/// selection and picker mode, `loadWorkspace`'s `readPrefs` / `readMap`,
/// `readKeybindingOverrides`, `readLocale`, `readTimeZone`, the theme
/// provider): each field falls back to its default on its own, so one broken
/// value never resets the rest. Values the page accepted but the engine's
/// rules refuse (an unknown model, a startup span over a day) also fall back
/// or are clamped here. The page's one-time inference of subscriptions from
/// the workspace rows needs the server's station list, so it stays in the
/// page.
pub mod legacy {
    use super::*;

    pub const SOURCES_KEY: &str = "qn.sources.v1";
    pub const SUBSCRIBED_KEY: &str = "qn.subscribed.v1";
    pub const HISTORY_SELECTION_KEY: &str = "qn.history.selection.v1";
    pub const PICKER_MODE_KEY: &str = "qn.history.pickerMode.v2";
    pub const MONITOR_KEYS: [&str; 4] = [
        "qn.monitor.v4",
        "qn.monitor.v3",
        "qn.monitor.v2",
        "qn.monitor.v1",
    ];
    pub const NTP_KEY: &str = "ntp.server";
    pub const WORKSPACE_KEY: &str = "qn.workspace.v2";
    pub const THEME_KEY: &str = "theme";
    pub const LOCALE_KEY: &str = "locale";
    pub const TIMEZONE_KEY: &str = "timezone";
    pub const KEYBINDINGS_KEY: &str = "qn.keybindings.v1";

    /// Every legacy key the page reads.
    pub const KEYS: [&str; 14] = [
        SOURCES_KEY,
        SUBSCRIBED_KEY,
        HISTORY_SELECTION_KEY,
        PICKER_MODE_KEY,
        MONITOR_KEYS[0],
        MONITOR_KEYS[1],
        MONITOR_KEYS[2],
        MONITOR_KEYS[3],
        NTP_KEY,
        WORKSPACE_KEY,
        THEME_KEY,
        LOCALE_KEY,
        TIMEZONE_KEY,
        KEYBINDINGS_KEY,
    ];

    /// Every legacy section, from `storage` (key → stored string). A missing
    /// key gives the section's defaults.
    pub fn sections_from_local_storage(storage: &BTreeMap<String, String>) -> Vec<LegacySection> {
        let get = |k: &str| storage.get(k).map(String::as_str);
        let parsed = |k: &str| get(k).and_then(|t| serde_json::from_str::<Value>(t).ok());
        let workspace = parsed(WORKSPACE_KEY).filter(Value::is_object);
        let prefs = workspace
            .as_ref()
            .and_then(|w| w.get("prefs"))
            .and_then(Value::as_object)
            .cloned();
        let mut out = vec![
            section(GeneralSettings::NAME, general(storage, prefs.as_ref())),
            section(TimeSettings::NAME, time(get(NTP_KEY))),
            section(SourcesSettings::NAME, sources(get(SOURCES_KEY))),
            section(Subscriptions::NAME, subscriptions(parsed(SUBSCRIBED_KEY))),
            section(
                StationsSettings::NAME,
                stations(parsed(HISTORY_SELECTION_KEY), get(PICKER_MODE_KEY)),
            ),
            section(MonitorSection::NAME, monitor(storage)),
        ];
        let (locate, display, channel_prefs) = from_prefs(prefs.as_ref());
        out.push(section(LocateSettings::NAME, locate));
        out.push(section(DisplaySettings::NAME, display));
        out.push(section(ChannelPrefsSettings::NAME, channel_prefs));
        out.push(section(
            MapSettings::NAME,
            map(workspace.as_ref().and_then(|w| w.get("map"))),
        ));
        out.push(section(
            KeybindingsSettings::NAME,
            keybindings(parsed(KEYBINDINGS_KEY)),
        ));
        out.push(section(
            WorkspaceDoc::NAME,
            workspace_doc(workspace.as_ref()),
        ));
        out
    }

    fn section<T: Serialize>(name: &str, value: T) -> LegacySection {
        LegacySection {
            section: name.to_owned(),
            data: serde_json::to_value(value).unwrap_or(Value::Null),
        }
    }

    fn one_of<T: DeserializeOwned + Default>(v: Option<&str>) -> T {
        v.and_then(|s| serde_json::from_value(Value::String(s.to_owned())).ok())
            .unwrap_or_default()
    }

    fn bool_or(v: Option<&Value>, fallback: bool) -> bool {
        v.and_then(Value::as_bool).unwrap_or(fallback)
    }

    fn finite(v: Option<&Value>) -> Option<f64> {
        v.and_then(Value::as_f64).filter(|x| x.is_finite())
    }

    /// `Math.round`: halves round up.
    fn js_round(x: f64) -> f64 {
        (x + 0.5).floor()
    }

    fn general(
        storage: &BTreeMap<String, String>,
        prefs: Option<&Map<String, Value>>,
    ) -> GeneralSettings {
        let get = |k: &str| storage.get(k).map(String::as_str);
        let d = GeneralSettings::default();
        let pref = |k: &str| prefs.and_then(|p| p.get(k));
        GeneralSettings {
            locale: one_of(get(LOCALE_KEY)),
            timezone: one_of(get(TIMEZONE_KEY)),
            theme: one_of(get(THEME_KEY)),
            run_in_background: bool_or(pref("runInBackground"), d.run_in_background),
            hardware_acceleration: bool_or(pref("hardwareAcceleration"), d.hardware_acceleration),
        }
    }

    fn time(stored: Option<&str>) -> TimeSettings {
        let host = stored
            .map(str::trim)
            .filter(|h| !h.is_empty() && validate_ntp_server(h).is_ok())
            .map(str::to_owned);
        TimeSettings { ntp_server: host }
    }

    fn sources(stored: Option<&str>) -> SourcesSettings {
        SourcesSettings {
            sources: crate::sources::sources_from_json(stored),
        }
    }

    fn subscriptions(parsed: Option<Value>) -> Subscriptions {
        let pinned = parsed
            .as_ref()
            .and_then(Value::as_array)
            .map(|items| {
                let texts: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                canonical_set(&texts)
            })
            .unwrap_or_default();
        Subscriptions {
            pinned,
            unpinned: Vec::new(),
        }
    }

    fn stations(selection: Option<Value>, picker: Option<&str>) -> StationsSettings {
        let mut history_selection: Vec<String> = selection
            .as_ref()
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        // Keys the engine's rules would refuse cannot be resolved anyway.
        history_selection.retain(|k| {
            k.split_once('|')
                .is_some_and(|(id, sta)| !id.is_empty() && valid_station_code(sta))
        });
        let mut out = StationsSettings {
            history_selection,
            picker_mode: if picker == Some("list") {
                PickerMode::List
            } else {
                PickerMode::Map
            },
            favourites: Vec::new(),
        };
        out.normalize();
        out
    }

    // The page's monitor ranges (`fe/monitor/settings.ts`).
    const STEP: (f64, f64) = (5.0, 300.0);
    const WINDOW: (f64, f64) = (60.0, 3600.0);
    const THRESHOLD: (f64, f64) = (0.0, 9.0);
    const WINDOW_STEPS: f64 = 2.0;
    const LEGACY_DEFAULT_STEP_S: f64 = 15.0;
    const LEGACY_DEFAULT_WINDOW_S: f64 = 240.0;
    const LEGACY_V2_DEFAULT_WINDOW_S: f64 = 3600.0;

    /// `readMonitorSettings`: v4, else the newest of v3, v2, v1 with the old
    /// defaults moved to the new ones, then `sanitizeMonitorSettings`.
    pub fn monitor(storage: &BTreeMap<String, String>) -> MonitorSection {
        let get = |k: &str| storage.get(k).map(String::as_str);
        if let Some(text) = get(MONITOR_KEYS[0]) {
            return MonitorSection(sanitize_monitor(serde_json::from_str(text).ok().as_ref()));
        }
        let v3 = get(MONITOR_KEYS[1]);
        let v2 = if v3.is_none() {
            get(MONITOR_KEYS[2])
        } else {
            None
        };
        let v1 = if v3.is_none() && v2.is_none() {
            get(MONITOR_KEYS[3])
        } else {
            None
        };
        let Some(text) = v3.or(v2).or(v1) else {
            return MonitorSection(sanitize_monitor(None));
        };
        let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(text) else {
            return MonitorSection(sanitize_monitor(None));
        };
        let base = MonitorSettings::default();
        let is = |v: Option<&Value>, x: f64| v.and_then(Value::as_f64) == Some(x);
        if is(m.get("step_s"), LEGACY_DEFAULT_STEP_S) {
            m.insert("step_s".into(), json!(base.step_s));
        }
        if is(m.get("window_s"), LEGACY_DEFAULT_WINDOW_S)
            || (v2.is_some() && is(m.get("window_s"), LEGACY_V2_DEFAULT_WINDOW_S))
        {
            m.insert("window_s".into(), json!(base.window_s));
        }
        if m.get("autostart") == Some(&Value::Bool(false)) {
            m.insert("autostart".into(), Value::Bool(true));
        }
        MonitorSection(sanitize_monitor(Some(&Value::Object(m))))
    }

    fn whole_in(v: f64, (lo, hi): (f64, f64)) -> bool {
        v.fract() == 0.0 && (lo..=hi).contains(&v)
    }

    /// `sanitizeMonitorSettings`: each field falls back on its own.
    fn sanitize_monitor(raw: Option<&Value>) -> MonitorSettings {
        let base = MonitorSettings::default();
        let Some(m) = raw.and_then(Value::as_object) else {
            return base;
        };
        let step = finite(m.get("step_s"))
            .filter(|&v| whole_in(v, STEP))
            .unwrap_or(base.step_s);
        let window = finite(m.get("window_s"))
            .filter(|&v| whole_in(v, WINDOW) && v >= step * WINDOW_STEPS)
            .unwrap_or(base.window_s.max(step * WINDOW_STEPS));
        let notify = finite(m.get("notify_magnitude"))
            .filter(|v| (THRESHOLD.0..=THRESHOLD.1).contains(v))
            .map(|v| js_round(v * 10.0) / 10.0)
            .unwrap_or(base.notify_magnitude);
        let exclude = m
            .get("exclude")
            .and_then(Value::as_array)
            .and_then(|codes| check_exclude(codes))
            .unwrap_or_default();
        MonitorSettings {
            step_s: step,
            window_s: window,
            notify_magnitude: notify,
            sound: bool_or(m.get("sound"), base.sound),
            popup: bool_or(m.get("popup"), base.popup),
            autostart: bool_or(m.get("autostart"), base.autostart),
            exclude,
        }
    }

    /// `checkExclude`: upper-case `NET.STA` codes (1–2 and 1–5 letters or
    /// digits), first-seen order; any bad code rejects the whole list.
    fn check_exclude(codes: &[Value]) -> Option<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for code in codes.iter().filter_map(Value::as_str) {
            for part in code.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、'))
            {
                let code = part.trim().to_uppercase();
                if code.is_empty() {
                    continue;
                }
                let ok = code.split_once('.').is_some_and(|(net, sta)| {
                    (1..=2).contains(&net.len())
                        && (1..=5).contains(&sta.len())
                        && net
                            .chars()
                            .chain(sta.chars())
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                });
                if !ok {
                    return None;
                }
                if !out.contains(&code) {
                    out.push(code);
                }
            }
        }
        Some(out)
    }

    const SPECTRO_DB_LIMIT_JS: f64 = 240.0;

    /// `normalizeSpectroDb`.
    fn spectro_db(v: Option<&Value>, fallback: SpectroDb) -> SpectroDb {
        let Some(m) = v.and_then(Value::as_object) else {
            return fallback;
        };
        let mode = match m.get("mode").and_then(Value::as_str) {
            Some("manual") => SpectroDbMode::Manual,
            Some("auto") => SpectroDbMode::Auto,
            _ => fallback.mode,
        };
        let clamp = |x: f64| x.clamp(-SPECTRO_DB_LIMIT_JS, SPECTRO_DB_LIMIT_JS);
        let min = finite(m.get("min")).map_or(fallback.min, clamp);
        let max = finite(m.get("max")).map_or(fallback.max, clamp);
        if max > min {
            SpectroDb { mode, min, max }
        } else {
            SpectroDb {
                mode,
                min: fallback.min,
                max: fallback.max,
            }
        }
    }

    /// `normalizeSpectroWindowS`: clamped, rounded to 2 decimals.
    fn spectro_window(v: Option<&Value>, fallback: f64) -> f64 {
        match finite(v).filter(|&x| x > 0.0) {
            Some(x) => {
                js_round(x.clamp(MIN_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S) * 100.0) / 100.0
            }
            None => fallback,
        }
    }

    /// `readPrefs` → `locate`, `display`, `channel_prefs`.
    fn from_prefs(
        prefs: Option<&Map<String, Value>>,
    ) -> (LocateSettings, DisplaySettings, ChannelPrefsSettings) {
        let dl = LocateSettings::default();
        let dd = DisplaySettings::default();
        let Some(p) = prefs else {
            return (dl, dd, ChannelPrefsSettings::default());
        };
        let text = |k: &str| p.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
        let method = text("method")
            .filter(|m| PICK_METHODS.contains(m))
            .map_or(dl.method.clone(), str::to_owned);
        let model = text("model")
            .filter(|m| model_ids().contains(m))
            .map_or(dl.model.clone(), str::to_owned);
        let locate = LocateSettings {
            method,
            model,
            station_terms: bool_or(p.get("stationTerms"), dl.station_terms),
        };
        let global_db = spectro_db(p.get("spectroDb"), dd.spectro_db);
        let row_height_px = match p.get("rowHeightPx") {
            Some(Value::Null) => None,
            v => finite(v)
                .map(|x| js_round(x.clamp(48.0, 360.0)) as u32)
                .or(dd.row_height_px),
        };
        let display = DisplaySettings {
            pick_display: one_of(text("pickDisplay")),
            row_height_px,
            // `clampSpan`, then the engine's one-day limit.
            startup_span_s: finite(p.get("startupSpanS"))
                .map_or(dd.startup_span_s, |x| x.clamp(0.5, MAX_STARTUP_SPAN_S)),
            spectro_palette: one_of(text("spectroPalette")),
            spectro_db: global_db,
            spectro_window_s: spectro_window(p.get("spectroWindowS"), dd.spectro_window_s),
        };
        let mut channels: BTreeMap<String, ChannelPrefs> = BTreeMap::new();
        if let Some(m) = p.get("channelSpectroDb").and_then(Value::as_object) {
            for (key, entry) in m {
                if let Some(k) = canonical_nslc(key).filter(|_| entry.is_object()) {
                    channels.entry(k).or_default().spectro_db =
                        Some(spectro_db(Some(entry), global_db));
                }
            }
        }
        if let Some(m) = p.get("channelSpectroWindowS").and_then(Value::as_object) {
            for (key, entry) in m {
                let w = finite(Some(entry)).filter(|&x| x > 0.0);
                if let (Some(k), Some(w)) = (canonical_nslc(key), w) {
                    channels.entry(k).or_default().spectro_window_s =
                        Some(spectro_window(Some(&json!(w)), dd.spectro_window_s));
                }
            }
        }
        (locate, display, ChannelPrefsSettings { channels })
    }

    /// `readMap`.
    fn map(v: Option<&Value>) -> MapSettings {
        let d = MapSettings::default();
        let Some(m) = v.and_then(Value::as_object) else {
            return d;
        };
        MapSettings {
            base: one_of(m.get("base").and_then(Value::as_str)),
            show_catalog: bool_or(m.get("showCatalog"), d.show_catalog),
            show_labels: bool_or(m.get("showLabels"), d.show_labels),
            show_circles: bool_or(m.get("showCircles"), d.show_circles),
        }
    }

    /// `readKeybindingOverrides`, without the id and key checks the app makes
    /// when it loads the section.
    fn keybindings(parsed: Option<Value>) -> KeybindingsSettings {
        let mut overrides = BTreeMap::new();
        if let Some(Value::Object(m)) = parsed {
            for (id, combo) in m {
                let Some(c) = combo.as_object() else {
                    continue;
                };
                let Some(key) = c
                    .get("key")
                    .and_then(Value::as_str)
                    .filter(|k| !k.is_empty())
                else {
                    continue;
                };
                let mut clean = Map::new();
                clean.insert("key".into(), json!(key));
                for flag in ["mod", "shift", "alt"] {
                    match c.get(flag) {
                        None => {}
                        Some(Value::Bool(true)) => {
                            clean.insert(flag.into(), Value::Bool(true));
                        }
                        Some(Value::Bool(false)) => {}
                        Some(_) => {
                            clean.clear();
                            break;
                        }
                    }
                }
                if !clean.is_empty() {
                    overrides.insert(id, Value::Object(clean));
                }
            }
        }
        KeybindingsSettings { overrides }
    }

    /// The layout slices of `qn.workspace.v2`, renamed to snake_case. The app
    /// validates them when it loads the section; the dead `top` slice is
    /// dropped.
    fn workspace_doc(workspace: Option<&Value>) -> WorkspaceDoc {
        let Some(w) = workspace.and_then(Value::as_object) else {
            return WorkspaceDoc::default();
        };
        let mut out = Map::new();
        for (from, to) in [
            ("rows", "rows"),
            ("liveSpan", "live_span_s"),
            ("filter", "filter"),
            ("lastFilter", "last_filter"),
            ("left", "left"),
            ("eventPanel", "event_panel"),
            ("heli", "heli"),
            ("autoSeen", "auto_seen"),
        ] {
            if let Some(v) = w.get(from) {
                out.insert(to.to_owned(), v.clone());
            }
        }
        WorkspaceDoc(out)
    }
}
