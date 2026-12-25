//! Instrument responses: the parsers and the epochs in the settings store.
//!
//! Parses and indexes time-bounded instrument responses from:
//! - **SEED RESP** (`RESP.*`, `*.resp`, rdseed / GDMS `output=RESP`)
//! - **SeisComP3 XML** (`sc3ml` `<seiscomp><Inventory>`)
//! - **FDSN StationXML** (`<FDSNStationXML>`)
//!
//! Every epoch retains its exact `[start, end]` validity window keyed by
//! `(net, sta, loc, cha, start_ms)`, in the store's `response_epochs` table
//! ([`ResponseStore`], P15). Importing files or directories upserts, so
//! duplicate epochs (even from different filenames or formats) are cleanly
//! overwritten while distinct historical time ranges are preserved.
//!
//! Beside the saved epochs, a process keeps **temporary** ones: a second
//! [`ResponseStore`] over a private in-memory store, for a response the user
//! wants only until QuakeNeko quits. They are never written to disk and never
//! touch a saved epoch; a lookup prefers them at the same channel match
//! ([`lookup_in_stores`]).
//!
//! - [`store`](ResponseStore): the typed view, the installed stores and the
//!   free functions engines call;
//! - [`ResponsesCodec`]: the `responses` section of the settings archive;
//! - [`classify_dropped_paths`]: response files told from everything else a
//!   user drops on a window.

mod codec;
mod sniff;
mod store;

pub use codec::{RESPONSES_CODEC, RESPONSES_SCHEMA, RESPONSES_SECTION, ResponsesCodec};
pub use sniff::{
    DroppedPaths, MAX_DROP_FILES, SNIFF_BYTES, classify_dropped_paths, is_response_file,
    looks_like_response,
};
#[cfg(test)]
pub(crate) use store::INSTALL_TEST_LOCK;
pub use store::{
    RESPONSES_TABLE, ResponseOrigin, ResponseStore, clear_responses, clear_temporary_responses,
    combined_summary_with_revision, delete_response_epoch, delete_temporary_response_epoch,
    has_response_at, import_response_paths, import_stationxml_str, import_temporary_response_paths,
    install_responses, install_temporary_responses, installed_responses,
    installed_temporary_responses, lookup_in_stores, lookup_response, lookup_response_hit,
    query_responses, query_temporary_responses, responses_summary, save_temporary_response_epoch,
    save_temporary_responses,
};

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use num_complex::Complex64;
use qn_core::{Nslc, ResponseUnits};
use qn_dsp::{FirSymmetry, RespDecimation, RespEpoch, RespFilter, RespFir, RespPaz, RespStage};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;

/// Counts from the most recent import operation.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ResponseImportStats {
    pub files_scanned: usize,
    pub added: usize,
    pub replaced: usize,
    pub errors: Vec<String>,
}

/// Summary of the SQLite response store shown in Settings and Analysis windows.
///
/// The counts and `last_import` are the saved epochs'. The `temporary_*`
/// fields count the temporary epochs ([`combined_summary_with_revision`]);
/// they are zero in the summary of one store alone.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ResponseInventorySummary {
    pub db_path: String,
    pub station_count: usize,
    pub channel_count: usize,
    pub epoch_count: usize,
    pub formats: Vec<String>,
    pub last_import: Option<ResponseImportStats>,
    /// Stations with a temporary epoch.
    pub temporary_station_count: usize,
    /// Channels with a temporary epoch.
    pub temporary_channel_count: usize,
    /// Temporary epochs: kept until QuakeNeko quits, never written to disk.
    pub temporary_epoch_count: usize,
    /// Counts from the most recent temporary import.
    pub temporary_last_import: Option<ResponseImportStats>,
}

/// One searchable epoch row returned to the Settings management table.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResponseEpochEntry {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
    pub start_ms: i64,
    pub start: f64,
    pub end: Option<f64>,
    pub format: String,
    pub source_file: String,
    pub stage_count: usize,
    pub sensitivity: Option<f64>,
    pub input_units: String,
    /// A temporary epoch: kept until QuakeNeko quits, never written to disk.
    pub temporary: bool,
}

/// Time validity window of an available epoch (used when a channel exists at other times).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResponseEpochSpan {
    pub start: f64,
    pub end: Option<f64>,
    pub source_file: String,
    pub format: String,
}

/// Result of looking up a channel's instrument response at a specific UTC timestamp.
#[derive(Clone, Debug)]
pub enum ResponseLookup {
    Matched(RespEpoch),
    OutOfRange(Vec<ResponseEpochSpan>),
    NotFound,
}

/// How closely the channel of a found epoch matches the channel looked up,
/// closest first: an exact match beats every fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseMatch {
    /// The same network, station, location and channel codes.
    Exact,
    /// The same channel at another location code (`""` ↔ `"00"`, or the
    /// only other location stored).
    Location,
    /// The horizontal alias of the channel (`N` ↔ `1`, `E` ↔ `2`).
    Alias,
    /// The horizontal alias at another location code.
    AliasLocation,
}

/// A lookup across the temporary and the saved epochs ([`lookup_in_stores`]):
/// the answer, how its channel matched, and which store it came from.
#[derive(Clone, Debug)]
pub struct ResponseHit {
    pub lookup: ResponseLookup,
    /// How the matched epoch's channel matched; `None` unless
    /// [`ResponseLookup::Matched`].
    pub level: Option<ResponseMatch>,
    /// The matched epoch is a temporary one.
    pub temporary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ChannelKey {
    net: String,
    sta: String,
    loc: String,
    cha: String,
}

impl ChannelKey {
    fn from_parts(net: &str, sta: &str, loc: &str, cha: &str) -> Self {
        Self {
            net: net.trim().to_ascii_uppercase(),
            sta: sta.trim().to_ascii_uppercase(),
            loc: normalize_loc(loc),
            cha: cha.trim().to_ascii_uppercase(),
        }
    }

    fn from_nslc(n: &Nslc) -> Self {
        Self::from_parts(&n.net, &n.sta, &n.loc, &n.cha)
    }
}

fn normalize_loc(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || t == "--" || t == "??" {
        String::new()
    } else {
        t.to_ascii_uppercase()
    }
}

/// Maps orthogonal horizontal component suffixes `N <-> 1` and `E <-> 2` so
/// waveforms labeled `HHN/HHE` still match `HH1/HH2` responses (and vice versa).
fn horizontal_alias(cha: &str) -> Option<String> {
    let bytes = cha.as_bytes();
    if bytes.len() != 3 {
        return None;
    }
    let alt = match bytes[2] {
        b'N' => '1',
        b'1' => 'N',
        b'E' => '2',
        b'2' => 'E',
        _ => return None,
    };
    let mut out = String::with_capacity(3);
    out.push_str(&cha[..2]);
    out.push(alt);
    Some(out)
}

fn epoch_to_ms(sec: f64) -> i64 {
    (sec * 1000.0).round() as i64
}

fn now_unix_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_response_file(path: &Path, label: &str) -> Result<Vec<RespEpoch>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read error: {e}"))?;
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(Vec::new());
    };
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if is_seiscomp_xml(trimmed) {
        parse_seiscomp_xml(trimmed, label)
    } else if is_station_xml(trimmed) {
        parse_stationxml_responses(trimmed, label)
    } else if is_seed_resp(trimmed) {
        parse_seed_resp(trimmed, label)
    } else {
        Ok(Vec::new())
    }
}

fn collect_files_with_labels(
    root: &Path,
    dir: &Path,
    root_name: &str,
    out: &mut Vec<(PathBuf, String)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_files_with_labels(root, &path, root_name, out);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            let label = if root_name.is_empty() {
                rel
            } else {
                format!("{root_name}/{rel}")
            };
            out.push((path, label));
        }
    }
}

// ---------------------------------------------------------------------------
// Format detection
// ---------------------------------------------------------------------------

/// At most the first `max` bytes of `text`, cut at a character boundary.
fn text_head(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A SeisComP XML document: its `<seiscomp>` root, or the SeisComP schema
/// namespace (`…/ns/seiscomp3-schema/…`) when the root has a prefix.
fn is_seiscomp_xml(text: &str) -> bool {
    let head = text_head(text, 1024);
    head.contains("<seiscomp") || head.contains("/ns/seiscomp")
}

/// An FDSN StationXML document: its `<FDSNStationXML>` root, or the
/// StationXML namespace (`http://www.fdsn.org/xml/station/1`) when the root
/// has a prefix.
fn is_station_xml(text: &str) -> bool {
    let head = text_head(text, 1024);
    head.contains("<FDSNStationXML") || head.contains("fdsn.org/xml/station")
}

fn is_seed_resp(text: &str) -> bool {
    text.lines()
        .take(80)
        .any(|l| l.starts_with("B050F") || l.starts_with("B052F"))
}

// ---------------------------------------------------------------------------
// 1. SEED RESP parser (B050, B052, B053, B054, B057, B058, B061)
// ---------------------------------------------------------------------------

struct Blockette {
    kind: String,
    fields: HashMap<String, Vec<String>>,
}

fn parse_blockette_line(line: &str) -> Option<(String, String, String)> {
    let b = line.as_bytes();
    if b.len() < 9 || b[0] != b'B' || b[4] != b'F' {
        return None;
    }
    let kind = &line[1..4];
    if !kind.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = &line[4..];
    let ws = rest.find(|c: char| c.is_ascii_whitespace())?;
    let field = &rest[..ws];
    let value = rest[ws..].trim_start();
    Some((kind.to_string(), field.to_string(), value.to_string()))
}

fn split_blockettes(text: &str) -> Vec<Blockette> {
    let mut out: Vec<Blockette> = Vec::new();
    for line in text.lines() {
        let Some((kind, field, rest)) = parse_blockette_line(line) else {
            continue;
        };
        let start_new = out
            .last()
            .is_none_or(|cur| cur.kind != kind || field == "F03");
        if start_new {
            out.push(Blockette {
                kind,
                fields: HashMap::new(),
            });
        }
        out.last_mut()
            .unwrap()
            .fields
            .entry(field)
            .or_default()
            .push(rest);
    }
    out
}

fn resp_field(b: &Blockette, code: &str) -> Result<String, String> {
    let raw = b
        .fields
        .get(code)
        .and_then(|v| v.first())
        .ok_or_else(|| format!("B{} missing {}", b.kind, code))?;
    Ok(match raw.find(':') {
        Some(i) => raw[i + 1..].trim().to_string(),
        None => raw.trim().to_string(),
    })
}

fn resp_f64(b: &Blockette, code: &str) -> Result<f64, String> {
    let s = resp_field(b, code)?;
    let tok = s.split_whitespace().next().unwrap_or("");
    tok.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("B{}{code} invalid number {s:?}", b.kind))
}

fn resp_unit(b: &Blockette, code: &str) -> Result<String, String> {
    let s = resp_field(b, code)?;
    Ok(s.split(" - ")
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase())
}

fn resp_rows(b: &Blockette, code: &str, expected: usize) -> Result<Vec<Vec<f64>>, String> {
    if expected == 0 {
        return Ok(Vec::new());
    }
    let lines = b.fields.get(code).map(Vec::as_slice).unwrap_or(&[]);
    if lines.len() != expected {
        return Err(format!(
            "B{}{code}: expected {expected} rows, got {}",
            b.kind,
            lines.len()
        ));
    }
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let vals: Vec<f64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|tok| tok.parse::<f64>().ok())
            .collect();
        out.push(vals);
    }
    Ok(out)
}

/// Parses SEED RESP date `"2020,163,00:00:00.0000"` → UTC Unix epoch seconds; `"No Ending Time"` → `None`.
fn parse_resp_date(raw: &str) -> Result<Option<f64>, String> {
    let t = raw.trim();
    if t.is_empty() || t.to_ascii_lowercase().contains("no ending time") {
        return Ok(None);
    }
    let parts: Vec<&str> = t.split(',').collect();
    if parts.len() < 2 {
        return Err(format!("invalid RESP date {raw:?}"));
    }
    let year: i32 = parts[0]
        .trim()
        .parse()
        .map_err(|_| format!("invalid RESP year in {raw:?}"))?;
    let doy: u32 = parts[1]
        .trim()
        .parse()
        .map_err(|_| format!("invalid RESP DOY in {raw:?}"))?;
    let date = NaiveDate::from_yo_opt(year, doy)
        .ok_or_else(|| format!("invalid RESP year/DOY {year},{doy}"))?;
    let (h, m, s_f64) = if let Some(hms) = parts.get(2) {
        let tparts: Vec<&str> = hms.trim().split(':').collect();
        let h: u32 = tparts.first().and_then(|v| v.parse().ok()).unwrap_or(0);
        let m: u32 = tparts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        let s: f64 = tparts.get(2).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        (h, m, s)
    } else {
        (0, 0, 0.0)
    };
    let sec = s_f64.floor() as u32;
    let nanos = ((s_f64 - sec as f64) * 1e9)
        .round()
        .clamp(0.0, 999_999_999.0) as u32;
    let time =
        NaiveTime::from_hms_nano_opt(h.min(23), m.min(59), sec.min(59), nanos).unwrap_or_default();
    let dt = Utc.from_utc_datetime(&NaiveDateTime::new(date, time));
    Ok(Some(
        dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9,
    ))
}

/// Stage `sequence` with nothing filled in yet.
fn empty_stage(sequence: u32) -> RespStage {
    RespStage {
        sequence,
        input_units: String::new(),
        output_units: String::new(),
        filter: None,
        decimation: None,
        gain: None,
    }
}

/// Parses a SEED RESP text file containing one or more channel epochs.
fn parse_seed_resp(text: &str, source_file: &str) -> Result<Vec<RespEpoch>, String> {
    let mut epochs: Vec<RespEpoch> = Vec::new();
    let mut current: Option<RespEpoch> = None;
    let mut stage_map: BTreeMap<u32, RespStage> = BTreeMap::new();

    let finish = |cur: &mut Option<RespEpoch>,
                  stages: &mut BTreeMap<u32, RespStage>,
                  out: &mut Vec<RespEpoch>| {
        if let Some(mut ep) = cur.take() {
            ep.stages = std::mem::take(stages).into_values().collect();
            if !ep.stages.is_empty() && !ep.sta.is_empty() && !ep.cha.is_empty() {
                out.push(ep);
            }
        }
    };

    for b in split_blockettes(text) {
        match b.kind.as_str() {
            "050" => {
                finish(&mut current, &mut stage_map, &mut epochs);
                current = Some(RespEpoch {
                    net: resp_field(&b, "F16")?,
                    sta: resp_field(&b, "F03")?,
                    loc: String::new(),
                    cha: String::new(),
                    start: 0.0,
                    end: None,
                    stages: Vec::new(),
                    sensitivity: None,
                    source_file: source_file.to_string(),
                    format: "SEED RESP".to_string(),
                });
            }
            "052" => {
                let ep = current
                    .as_mut()
                    .ok_or_else(|| "B052 before B050".to_string())?;
                ep.loc = normalize_loc(&resp_field(&b, "F03")?);
                ep.cha = resp_field(&b, "F04")?;
                ep.start = parse_resp_date(&resp_field(&b, "F22")?)?
                    .ok_or_else(|| "RESP epoch missing start date".to_string())?;
                ep.end = parse_resp_date(&resp_field(&b, "F23")?)?;
            }
            "053" => {
                let kind_ch = resp_field(&b, "F03")?.chars().next().unwrap_or('?');
                if kind_ch != 'A' && kind_ch != 'B' {
                    return Err(format!("unsupported B053 transfer function '{kind_ch}'"));
                }
                let seq = resp_f64(&b, "F04")? as u32;
                let n_z = resp_f64(&b, "F09")? as usize;
                let n_p = resp_f64(&b, "F14")? as usize;
                let zeros = resp_rows(&b, "F10-13", n_z)?
                    .into_iter()
                    .filter(|r| r.len() >= 2)
                    .map(|r| Complex64::new(r[0], r[1]))
                    .collect();
                let poles = resp_rows(&b, "F15-18", n_p)?
                    .into_iter()
                    .filter(|r| r.len() >= 2)
                    .map(|r| Complex64::new(r[0], r[1]))
                    .collect();
                let stage = stage_map.entry(seq).or_insert_with(|| empty_stage(seq));
                stage.input_units = resp_unit(&b, "F05")?;
                stage.output_units = resp_unit(&b, "F06")?;
                stage.filter = Some(RespFilter::Paz(RespPaz {
                    laplace_hz: kind_ch == 'B',
                    a0: resp_f64(&b, "F07")?,
                    a0_freq: resp_f64(&b, "F08")?,
                    zeros,
                    poles,
                }));
            }
            "054" => {
                let kind_ch = resp_field(&b, "F03")?.chars().next().unwrap_or('?');
                if kind_ch != 'D' {
                    return Err(format!("unsupported B054 type '{kind_ch}'"));
                }
                let n_den = resp_f64(&b, "F10")? as usize;
                if n_den != 0 {
                    return Err("unsupported IIR B054 (non-zero denominators)".into());
                }
                let seq = resp_f64(&b, "F04")? as u32;
                let n_num = resp_f64(&b, "F07")? as usize;
                let coeffs: Vec<f64> = resp_rows(&b, "F08-09", n_num)?
                    .into_iter()
                    .filter_map(|r| r.first().copied())
                    .collect();
                let stage = stage_map.entry(seq).or_insert_with(|| empty_stage(seq));
                stage.input_units = resp_unit(&b, "F05")?;
                stage.output_units = resp_unit(&b, "F06")?;
                match &mut stage.filter {
                    Some(RespFilter::Fir(f)) if f.symmetry == FirSymmetry::Asym => {
                        f.coeffs.extend(coeffs);
                    }
                    _ => {
                        stage.filter = Some(RespFilter::Fir(RespFir {
                            symmetry: FirSymmetry::Asym,
                            coeffs,
                        }));
                    }
                }
            }
            "061" => {
                let code = resp_field(&b, "F05")?.chars().next().unwrap_or('?');
                let symmetry = match code {
                    'A' => FirSymmetry::Asym,
                    'B' => FirSymmetry::Sym1,
                    'C' => FirSymmetry::Sym2,
                    _ => return Err(format!("invalid B061 symmetry '{code}'")),
                };
                let seq = resp_f64(&b, "F03")? as u32;
                let n_c = resp_f64(&b, "F08")? as usize;
                let coeffs: Vec<f64> = resp_rows(&b, "F09", n_c)?
                    .into_iter()
                    .filter_map(|r| r.first().copied())
                    .collect();
                let stage = stage_map.entry(seq).or_insert_with(|| empty_stage(seq));
                stage.input_units = resp_unit(&b, "F06")?;
                stage.output_units = resp_unit(&b, "F07")?;
                match &mut stage.filter {
                    Some(RespFilter::Fir(f)) if f.symmetry == symmetry => {
                        f.coeffs.extend(coeffs);
                    }
                    _ => {
                        stage.filter = Some(RespFilter::Fir(RespFir { symmetry, coeffs }));
                    }
                }
            }
            "057" => {
                let seq = resp_f64(&b, "F03")? as u32;
                let stage = stage_map.entry(seq).or_insert_with(|| empty_stage(seq));
                stage.decimation = Some(RespDecimation {
                    input_sample_rate: resp_f64(&b, "F04")?,
                    factor: resp_f64(&b, "F05")? as u32,
                    offset: resp_f64(&b, "F06")? as i32,
                    estimated_delay: resp_f64(&b, "F07")?,
                    correction_applied: resp_f64(&b, "F08")?,
                });
            }
            "058" => {
                let seq = resp_f64(&b, "F03")? as u32;
                let gain = resp_f64(&b, "F04")?;
                let freq = resp_f64(&b, "F05")?;
                if seq == 0 {
                    if let Some(ep) = current.as_mut() {
                        ep.sensitivity = Some((gain, freq));
                    }
                } else {
                    let stage = stage_map.entry(seq).or_insert_with(|| empty_stage(seq));
                    stage.gain = Some((gain, freq));
                }
            }
            _ => {}
        }
    }
    finish(&mut current, &mut stage_map, &mut epochs);
    Ok(epochs)
}

// ---------------------------------------------------------------------------
// 2. SeisComP3 XML (`sc3ml`) parser
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Sc3Sensor {
    response_id: String,
    unit: String,
}

#[derive(Default)]
struct Sc3Datalogger {
    gain: f64,
}

#[derive(Default)]
struct Sc3Paz {
    kind: char,
    gain: f64,
    gain_freq: f64,
    norm_factor: f64,
    norm_freq: f64,
    zeros: Vec<Complex64>,
    poles: Vec<Complex64>,
}

#[derive(Default)]
struct Sc3Stream {
    net: String,
    sta: String,
    loc: String,
    cha: String,
    sensor_id: String,
    datalogger_id: String,
    start: f64,
    end: Option<f64>,
    gain: Option<f64>,
    gain_freq: Option<f64>,
    gain_unit: String,
}

fn parse_iso_utc(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
        return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9);
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.fZ",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(t, fmt) {
            let dt = Utc.from_utc_datetime(&ndt);
            return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9);
        }
    }
    None
}

fn parse_complex_pairs(raw: &str) -> Vec<Complex64> {
    let mut out = Vec::new();
    for chunk in raw.split(')') {
        let Some(open) = chunk.find('(') else {
            continue;
        };
        let inside = &chunk[open + 1..];
        let mut parts = inside.split(',');
        let re = parts.next().and_then(|s| s.trim().parse::<f64>().ok());
        let im = parts.next().and_then(|s| s.trim().parse::<f64>().ok());
        if let (Some(r), Some(i)) = (re, im) {
            out.push(Complex64::new(r, i));
        }
    }
    out
}

fn xml_attr(e: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name {
            return String::from_utf8(attr.value.into_owned()).ok();
        }
    }
    None
}

/// Sets `slot` to the number `val` holds; leaves it when `val` holds none.
fn set_parsed<T: std::str::FromStr>(slot: &mut T, val: &str) {
    if let Ok(v) = val.parse() {
        *slot = v;
    }
}

fn local_name(bytes: &[u8]) -> &str {
    let s = std::str::from_utf8(bytes).unwrap_or("");
    s.rsplit(':').next().unwrap_or(s)
}

/// Parses a SeisComP3 inventory XML (`<seiscomp><Inventory>`) into `RespEpoch`s.
fn parse_seiscomp_xml(text: &str, source_file: &str) -> Result<Vec<RespEpoch>, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);

    let mut sensors: HashMap<String, Sc3Sensor> = HashMap::new();
    let mut dataloggers: HashMap<String, Sc3Datalogger> = HashMap::new();
    let mut pazes: HashMap<String, Sc3Paz> = HashMap::new();
    let mut streams: Vec<Sc3Stream> = Vec::new();

    let mut cur_sensor: Option<(String, Sc3Sensor)> = None;
    let mut cur_dl: Option<(String, Sc3Datalogger)> = None;
    let mut cur_paz: Option<(String, Sc3Paz)> = None;
    let mut cur_net = String::new();
    let mut cur_sta = String::new();
    let mut cur_loc = String::new();
    let mut cur_stream: Option<Sc3Stream> = None;
    let mut tag_stack: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "sensor" => {
                        let id = xml_attr(&e, b"publicID").unwrap_or_default();
                        let resp = xml_attr(&e, b"response").unwrap_or_default();
                        cur_sensor = Some((
                            id,
                            Sc3Sensor {
                                response_id: resp,
                                unit: String::new(),
                            },
                        ));
                    }
                    "datalogger" => {
                        let id = xml_attr(&e, b"publicID").unwrap_or_default();
                        cur_dl = Some((id, Sc3Datalogger { gain: 1.0 }));
                    }
                    "responsePAZ" => {
                        let id = xml_attr(&e, b"publicID").unwrap_or_default();
                        cur_paz = Some((
                            id,
                            Sc3Paz {
                                kind: 'A',
                                gain: 1.0,
                                gain_freq: 1.0,
                                norm_factor: 1.0,
                                norm_freq: 1.0,
                                zeros: Vec::new(),
                                poles: Vec::new(),
                            },
                        ));
                    }
                    "network" => {
                        cur_net = xml_attr(&e, b"code").unwrap_or_default();
                    }
                    "station" => {
                        cur_sta = xml_attr(&e, b"code").unwrap_or_default();
                    }
                    "sensorLocation" => {
                        cur_loc = normalize_loc(&xml_attr(&e, b"code").unwrap_or_default());
                    }
                    "stream" => {
                        cur_stream = Some(Sc3Stream {
                            net: cur_net.clone(),
                            sta: cur_sta.clone(),
                            loc: cur_loc.clone(),
                            cha: xml_attr(&e, b"code").unwrap_or_default(),
                            sensor_id: xml_attr(&e, b"sensor").unwrap_or_default(),
                            datalogger_id: xml_attr(&e, b"datalogger").unwrap_or_default(),
                            start: 0.0,
                            end: None,
                            gain: None,
                            gain_freq: None,
                            gain_unit: String::new(),
                        });
                    }
                    _ => {}
                }
                tag_stack.push(name);
            }
            Ok(Event::Text(t)) => {
                let val = t.decode().unwrap_or_default().trim().to_string();
                if val.is_empty() {
                    buf.clear();
                    continue;
                }
                let tag = tag_stack.last().map(String::as_str).unwrap_or("");
                if let Some((_, s)) = cur_sensor.as_mut() {
                    if tag == "unit" {
                        s.unit = val.to_ascii_uppercase();
                    }
                } else if let Some((_, dl)) = cur_dl.as_mut() {
                    if tag == "gain" {
                        set_parsed(&mut dl.gain, &val);
                    }
                } else if let Some((_, p)) = cur_paz.as_mut() {
                    match tag {
                        "type" => p.kind = val.chars().next().unwrap_or('A'),
                        "gain" => set_parsed(&mut p.gain, &val),
                        "gainFrequency" => set_parsed(&mut p.gain_freq, &val),
                        "normalizationFactor" => set_parsed(&mut p.norm_factor, &val),
                        "normalizationFrequency" => set_parsed(&mut p.norm_freq, &val),
                        "zeros" => p.zeros = parse_complex_pairs(&val),
                        "poles" => p.poles = parse_complex_pairs(&val),
                        _ => {}
                    }
                } else if let Some(st) = cur_stream.as_mut() {
                    match tag {
                        "start" => {
                            if let Some(ts) = parse_iso_utc(&val) {
                                st.start = ts;
                            }
                        }
                        "end" => {
                            st.end = parse_iso_utc(&val);
                        }
                        "gain" => {
                            st.gain = val.parse::<f64>().ok();
                        }
                        "gainFrequency" => {
                            st.gain_freq = val.parse::<f64>().ok();
                        }
                        "gainUnit" => {
                            st.gain_unit = val.to_ascii_uppercase();
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                match name {
                    "sensor" => {
                        if let Some((id, s)) = cur_sensor.take() {
                            sensors.insert(id, s);
                        }
                    }
                    "datalogger" => {
                        if let Some((id, dl)) = cur_dl.take() {
                            dataloggers.insert(id, dl);
                        }
                    }
                    "responsePAZ" => {
                        if let Some((id, p)) = cur_paz.take() {
                            pazes.insert(id, p);
                        }
                    }
                    "stream" => {
                        if let Some(st) = cur_stream.take() {
                            streams.push(st);
                        }
                    }
                    _ => {}
                }
                tag_stack.pop();
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML parse error: {err}")),
            _ => {}
        }
        buf.clear();
    }

    let mut out = Vec::new();
    for st in streams {
        let sensor = sensors.get(&st.sensor_id);
        let dl = dataloggers.get(&st.datalogger_id);
        let paz = sensor.and_then(|s| pazes.get(&s.response_id));

        let input_units = if !st.gain_unit.is_empty() {
            st.gain_unit.clone()
        } else {
            sensor.map(|s| s.unit.clone()).unwrap_or_default()
        };
        if input_units.is_empty() {
            continue;
        }
        let mut stages = Vec::new();
        let dl_gain = dl.map(|d| d.gain).unwrap_or(1.0);
        let mut sens_freq = st.gain_freq.unwrap_or(1.0);

        if let Some(p) = paz {
            let laplace_hz = p.kind == 'B';
            let is_flat_digital = p.kind == 'D' && p.zeros.is_empty() && p.poles.is_empty();
            sens_freq = st.gain_freq.unwrap_or(p.gain_freq);
            stages.push(RespStage {
                sequence: 1,
                input_units: input_units.clone(),
                output_units: if is_flat_digital {
                    "COUNTS".into()
                } else {
                    "V".into()
                },
                filter: Some(RespFilter::Paz(RespPaz {
                    laplace_hz,
                    a0: if p.norm_factor > 0.0 {
                        p.norm_factor
                    } else {
                        1.0
                    },
                    a0_freq: if p.norm_freq > 0.0 {
                        p.norm_freq
                    } else {
                        sens_freq
                    },
                    zeros: p.zeros.clone(),
                    poles: p.poles.clone(),
                })),
                decimation: None,
                gain: Some((p.gain, p.gain_freq)),
            });
            if dl_gain != 1.0 || !is_flat_digital {
                stages.push(RespStage {
                    sequence: 2,
                    input_units: "V".into(),
                    output_units: "COUNTS".into(),
                    filter: None,
                    decimation: None,
                    gain: Some((dl_gain, sens_freq)),
                });
            }
        } else if let Some(g) = st.gain {
            stages.push(RespStage {
                sequence: 1,
                input_units: input_units.clone(),
                output_units: "COUNTS".into(),
                filter: None,
                decimation: None,
                gain: Some((g, sens_freq)),
            });
        } else {
            continue;
        }

        let overall = st.gain.or_else(|| {
            paz.map(|p| p.gain * dl_gain)
                .filter(|v| v.is_finite() && *v != 0.0)
        });
        out.push(RespEpoch {
            net: st.net,
            sta: st.sta,
            loc: st.loc,
            cha: st.cha,
            start: st.start,
            end: st.end,
            stages,
            sensitivity: overall.map(|g| (g, sens_freq)),
            source_file: source_file.to_string(),
            format: "SeisComP XML".to_string(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 3. FDSN StationXML response parser
// ---------------------------------------------------------------------------

/// Parses FDSN StationXML (`<FDSNStationXML>`) channel responses with full
/// multi-stage PAZ / FIR / StageGain / InstrumentSensitivity and epoch dates.
pub fn parse_stationxml_responses(text: &str, source_file: &str) -> Result<Vec<RespEpoch>, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);

    let mut out = Vec::new();
    let mut cur_net = String::new();
    let mut cur_sta = String::new();
    let mut cur_ep: Option<RespEpoch> = None;
    let mut cur_stage: Option<RespStage> = None;
    let mut cur_paz: Option<RespPaz> = None;
    let mut cur_fir: Option<RespFir> = None;
    let mut cur_decim: Option<RespDecimation> = None;
    let mut cur_complex: Option<(bool, f64, f64)> = None; // (is_zero, re, im)
    let mut cur_stage_gain: Option<(f64, f64)> = None;
    let mut cur_sens: Option<(f64, f64)> = None;
    let mut sens_input_unit = String::new();
    let mut path: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().as_ref()).to_string();
                match name.as_str() {
                    "Network" => cur_net = xml_attr(&e, b"code").unwrap_or_default(),
                    "Station" => cur_sta = xml_attr(&e, b"code").unwrap_or_default(),
                    "Channel" => {
                        let cha = xml_attr(&e, b"code").unwrap_or_default();
                        let loc = normalize_loc(&xml_attr(&e, b"locationCode").unwrap_or_default());
                        let start = xml_attr(&e, b"startDate")
                            .and_then(|s| parse_iso_utc(&s))
                            .unwrap_or(0.0);
                        let end = xml_attr(&e, b"endDate").and_then(|s| parse_iso_utc(&s));
                        sens_input_unit.clear();
                        cur_ep = Some(RespEpoch {
                            net: cur_net.clone(),
                            sta: cur_sta.clone(),
                            loc,
                            cha,
                            start,
                            end,
                            stages: Vec::new(),
                            sensitivity: None,
                            source_file: source_file.to_string(),
                            format: "StationXML".to_string(),
                        });
                    }
                    "InstrumentSensitivity" => cur_sens = Some((0.0, 1.0)),
                    "Stage" => {
                        let seq = xml_attr(&e, b"number")
                            .and_then(|s| s.parse::<u32>().ok())
                            .unwrap_or(1);
                        cur_stage = Some(empty_stage(seq));
                    }
                    "PolesZeros" => {
                        cur_paz = Some(RespPaz {
                            laplace_hz: false,
                            a0: 1.0,
                            a0_freq: 1.0,
                            zeros: Vec::new(),
                            poles: Vec::new(),
                        });
                    }
                    "FIR" | "Coefficients" => {
                        cur_fir = Some(RespFir {
                            symmetry: FirSymmetry::Asym,
                            coeffs: Vec::new(),
                        });
                    }
                    "Decimation" => {
                        cur_decim = Some(RespDecimation {
                            input_sample_rate: 0.0,
                            factor: 1,
                            offset: 0,
                            estimated_delay: 0.0,
                            correction_applied: 0.0,
                        });
                    }
                    "StageGain" => cur_stage_gain = Some((0.0, 1.0)),
                    "Zero" => cur_complex = Some((true, 0.0, 0.0)),
                    "Pole" => cur_complex = Some((false, 0.0, 0.0)),
                    _ => {}
                }
                path.push(name);
            }
            Ok(Event::Text(t)) => {
                let val = t.decode().unwrap_or_default().trim().to_string();
                if val.is_empty() {
                    buf.clear();
                    continue;
                }
                let tag = path.last().map(String::as_str).unwrap_or("");
                let parent = path
                    .len()
                    .checked_sub(2)
                    .and_then(|i| path.get(i))
                    .map(String::as_str)
                    .unwrap_or("");

                if let Some((_, re, im)) = cur_complex.as_mut() {
                    match tag {
                        "Real" => set_parsed(re, &val),
                        "Imaginary" => set_parsed(im, &val),
                        _ => {}
                    }
                } else if let Some(p) = cur_paz.as_mut() {
                    match (parent, tag) {
                        (_, "PzTransferFunctionType") => {
                            p.laplace_hz = val.contains("HERTZ");
                        }
                        (_, "NormalizationFactor") => set_parsed(&mut p.a0, &val),
                        (_, "NormalizationFrequency") => set_parsed(&mut p.a0_freq, &val),
                        ("InputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.input_units = val.to_ascii_uppercase();
                            }
                        }
                        ("OutputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.output_units = val.to_ascii_uppercase();
                            }
                        }
                        _ => {}
                    }
                } else if let Some(f) = cur_fir.as_mut() {
                    match (parent, tag) {
                        (_, "Symmetry") => {
                            f.symmetry = match val.as_str() {
                                "ODD" => FirSymmetry::Sym1,
                                "EVEN" => FirSymmetry::Sym2,
                                _ => FirSymmetry::Asym,
                            };
                        }
                        (_, "NumeratorCoefficient") | (_, "Numerator") => {
                            if let Ok(v) = val.parse::<f64>() {
                                f.coeffs.push(v);
                            }
                        }
                        ("InputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.input_units = val.to_ascii_uppercase();
                            }
                        }
                        ("OutputUnits", "Name") => {
                            if let Some(st) = cur_stage.as_mut() {
                                st.output_units = val.to_ascii_uppercase();
                            }
                        }
                        _ => {}
                    }
                } else if let Some(d) = cur_decim.as_mut() {
                    match tag {
                        "InputSampleRate" => set_parsed(&mut d.input_sample_rate, &val),
                        "Factor" => set_parsed(&mut d.factor, &val),
                        "Offset" => set_parsed(&mut d.offset, &val),
                        "Delay" => set_parsed(&mut d.estimated_delay, &val),
                        "Correction" => set_parsed(&mut d.correction_applied, &val),
                        _ => {}
                    }
                } else if let Some((g, f)) = cur_stage_gain.as_mut() {
                    match tag {
                        "Value" => set_parsed(g, &val),
                        "Frequency" => set_parsed(f, &val),
                        _ => {}
                    }
                } else if let Some((g, f)) = cur_sens.as_mut() {
                    match (parent, tag) {
                        ("InstrumentSensitivity", "Value") => set_parsed(g, &val),
                        ("InstrumentSensitivity", "Frequency") => set_parsed(f, &val),
                        ("InputUnits", "Name") => {
                            sens_input_unit = val.to_ascii_uppercase();
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                match name {
                    "Zero" | "Pole" => {
                        if let (Some((is_zero, re, im)), Some(p)) =
                            (cur_complex.take(), cur_paz.as_mut())
                        {
                            let c = Complex64::new(re, im);
                            if is_zero {
                                p.zeros.push(c);
                            } else {
                                p.poles.push(c);
                            }
                        }
                    }
                    "PolesZeros" => {
                        if let (Some(p), Some(st)) = (cur_paz.take(), cur_stage.as_mut()) {
                            st.filter = Some(RespFilter::Paz(p));
                        }
                    }
                    "FIR" | "Coefficients" => {
                        if let (Some(f), Some(st)) = (cur_fir.take(), cur_stage.as_mut()) {
                            st.filter = Some(RespFilter::Fir(f));
                        }
                    }
                    "Decimation" => {
                        if let (Some(d), Some(st)) = (cur_decim.take(), cur_stage.as_mut()) {
                            st.decimation = Some(d);
                        }
                    }
                    "StageGain" => {
                        if let (Some(gf), Some(st)) = (cur_stage_gain.take(), cur_stage.as_mut()) {
                            st.gain = Some(gf);
                        }
                    }
                    "Stage" => {
                        if let (Some(st), Some(ep)) = (cur_stage.take(), cur_ep.as_mut()) {
                            ep.stages.push(st);
                        }
                    }
                    "InstrumentSensitivity" => {
                        if let (Some((g, f)), Some(ep)) = (cur_sens.take(), cur_ep.as_mut())
                            && g != 0.0
                        {
                            ep.sensitivity = Some((g, f));
                        }
                    }
                    "Channel" => {
                        if let Some(mut ep) = cur_ep.take() {
                            ep.stages.sort_by_key(|s| s.sequence);
                            // The sensitivity may name another unit than the
                            // first stage; the epoch has only the stage's.
                            if let (Some((g, _)), Some(first)) =
                                (ep.sensitivity.as_mut(), ep.stages.first())
                            {
                                let (units, per_si) = ResponseUnits::from_seed(&sens_input_unit);
                                let (stage_units, stage_per_si) =
                                    ResponseUnits::from_seed(&first.input_units);
                                if units == stage_units {
                                    *g *= per_si / stage_per_si;
                                }
                            }
                            if ep.stages.is_empty()
                                && let Some((g, f)) = ep.sensitivity
                                && !sens_input_unit.is_empty()
                            {
                                ep.stages.push(RespStage {
                                    sequence: 1,
                                    input_units: sens_input_unit.clone(),
                                    output_units: "COUNTS".into(),
                                    filter: None,
                                    decimation: None,
                                    gain: Some((g, f)),
                                });
                            }
                            if !ep.stages.is_empty() {
                                out.push(ep);
                            }
                        }
                    }
                    _ => {}
                }
                path.pop();
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("StationXML parse error: {err}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::OptionalExtension;

    #[test]
    fn parses_seiscomp_xml_vel_and_acc_streams() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<seiscomp xmlns="http://geofon.gfz-potsdam.de/ns/seiscomp3-schema/0.10" version="0.10">
  <Inventory>
    <sensor publicID="Sensor-VEL" response="PAZ-VEL"><unit>m/s</unit></sensor>
    <sensor publicID="Sensor-ACC" response="PAZ-ACC"><unit>m/s**2</unit></sensor>
    <datalogger publicID="DL-VEL"><gain>858993458.8</gain></datalogger>
    <datalogger publicID="DL-ACC"><gain>1</gain></datalogger>
    <responsePAZ publicID="PAZ-VEL">
      <type>A</type><gain>100</gain><gainFrequency>4.5</gainFrequency>
      <normalizationFactor>171.9985</normalizationFactor><normalizationFrequency>4.5</normalizationFrequency>
      <zeros>(0,0) (0,0)</zeros>
      <poles>(-2.221,2.222) (-2.221,-2.222) (-169.646,0)</poles>
    </responsePAZ>
    <responsePAZ publicID="PAZ-ACC">
      <type>D</type><gain>1670.703</gain><gainFrequency>1</gainFrequency>
      <normalizationFactor>1</normalizationFactor><normalizationFrequency>1</normalizationFrequency>
    </responsePAZ>
    <network code="CN">
      <station code="NMODS">
        <sensorLocation code="00">
          <stream code="EHZ" sensor="Sensor-VEL" datalogger="DL-VEL">
            <start>2020-01-01T00:00:00Z</start>
            <gain>85899345880</gain><gainFrequency>4.5</gainFrequency><gainUnit>m/s</gainUnit>
          </stream>
          <stream code="ENZ" sensor="Sensor-ACC" datalogger="DL-ACC">
            <start>2020-01-01T00:00:00Z</start>
            <end>2025-01-01T00:00:00Z</end>
            <gain>1670.703</gain><gainUnit>m/s**2</gainUnit>
          </stream>
        </sensorLocation>
      </station>
    </network>
  </Inventory>
</seiscomp>"#;
        let eps = parse_seiscomp_xml(xml, "seiscomp_xml.xml").unwrap();
        assert_eq!(eps.len(), 2);
        let ehz = eps.iter().find(|e| e.cha == "EHZ").unwrap();
        assert_eq!(ehz.net, "CN");
        assert_eq!(ehz.sta, "NMODS");
        assert_eq!(ehz.loc, "00");
        assert_eq!(ehz.stages.len(), 2);
        assert!(ehz.contains(1_700_000_000.0));
        assert!(!ehz.contains(1_500_000_000.0));

        let enz = eps.iter().find(|e| e.cha == "ENZ").unwrap();
        assert!(enz.contains(1_700_000_000.0));
        assert!(!enz.contains(1_800_000_000.0));
    }

    /// The overall sensitivity is kept in the unit of the first stage, the
    /// one the epoch names, whatever unit the document gives it in.
    #[test]
    fn a_sensitivity_follows_the_unit_of_the_first_stage() {
        let sensitivity = |sensitivity_unit: &str, stage_unit: &str| {
            let xml = format!(
                r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XX"><Station code="MIX">
    <Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <Response>
        <InstrumentSensitivity><Value>1e9</Value><Frequency>1</Frequency>
          <InputUnits><Name>{sensitivity_unit}</Name></InputUnits></InstrumentSensitivity>
        <Stage number="1"><PolesZeros><InputUnits><Name>{stage_unit}</Name></InputUnits>
          <Pole number="0"><Real>-1</Real><Imaginary>0</Imaginary></Pole></PolesZeros>
          <StageGain><Value>1</Value><Frequency>1</Frequency></StageGain></Stage>
      </Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
            );
            let epoch = parse_stationxml_responses(&xml, "x.xml").unwrap().remove(0);
            epoch.sensitivity.unwrap().0
        };
        assert_eq!(sensitivity("M/S", "M/S"), 1e9);
        assert_eq!(sensitivity("nm/s", "nm/s"), 1e9);
        assert_eq!(sensitivity("m/s", "nm/s"), 1.0);
        assert_eq!(sensitivity("NM/S", "M/S"), 1e18);
        assert_eq!(sensitivity("M/S", "V"), 1e9, "no unit to convert to");
    }

    #[test]
    fn parses_multi_epoch_seed_resp_and_matches_by_time() {
        let resp = r#"
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2008,358,00:00:00.0000
B052F23     End date:    2012,158,23:59:59.0000
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  1000.0
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           1000.0
B058F05     Frequency of sensitivity:              1.0
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2012,159,00:00:00.0000
B052F23     End date:    No Ending Time
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  2000.0
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           2000.0
B058F05     Frequency of sensitivity:              1.0
"#;
        let eps = parse_seed_resp(resp, "RESP.TW.ALS.10.HHZ").unwrap();
        assert_eq!(eps.len(), 2);
        let t_2010 = parse_iso_utc("2010-06-01T00:00:00Z").unwrap();
        let t_2020 = parse_iso_utc("2020-06-01T00:00:00Z").unwrap();
        let t_2005 = parse_iso_utc("2005-01-01T00:00:00Z").unwrap();
        assert_eq!(
            eps.iter()
                .find(|e| e.contains(t_2010))
                .unwrap()
                .overall_sensitivity(),
            1000.0
        );
        assert_eq!(
            eps.iter()
                .find(|e| e.contains(t_2020))
                .unwrap()
                .overall_sensitivity(),
            2000.0
        );
        assert!(eps.iter().find(|e| e.contains(t_2005)).is_none());
    }

    #[test]
    fn sqlite_store_imports_dedups_overwrites_queries_and_clears() {
        let tmp = std::env::temp_dir().join(format!("qn-resp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let resp_v1 = r#"
B050F03     Station:     ALS
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2012,159,00:00:00.0000
B052F23     End date:    No Ending Time
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  1000.0
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           1000.0
B058F05     Frequency of sensitivity:              1.0
"#;
        // Different filename, same (TW, ALS, 10, HHZ, 2012-159) epoch with updated gain 2500.0
        let resp_v2 = resp_v1.replace("1000.0", "2500.0");
        let f1 = tmp.join("RESP.TW.ALS.10.HHZ");
        let f2 = tmp.join("updated_als.resp");
        fs::write(&f1, resp_v1).unwrap();
        fs::write(&f2, resp_v2).unwrap();

        let store = ResponseStore::open_in_memory().unwrap();
        let changes = store.store().subscribe();
        let rev0 = store.revision().unwrap();
        let s1 = store.import_paths(&[f1]).unwrap();
        let rev1 = store.revision().unwrap();
        assert!(rev1 > rev0, "an import grows the revision");
        let change = changes.try_recv().expect("an import broadcasts a change");
        assert_eq!(change.tables, vec![RESPONSES_TABLE.to_string()]);
        assert_eq!(s1.epoch_count, 1);
        assert_eq!(s1.channel_count, 1);
        assert_eq!(s1.station_count, 1);
        assert_eq!(s1.last_import.as_ref().unwrap().added, 1);
        assert_eq!(s1.last_import.as_ref().unwrap().replaced, 0);

        let nslc = Nslc::new("TW", "ALS", "10", "HHZ");
        let t_2020 = parse_iso_utc("2020-06-01T00:00:00Z").unwrap();
        match store.lookup(&nslc, t_2020) {
            ResponseLookup::Matched(ep) => assert_eq!(ep.overall_sensitivity(), 1000.0),
            other => panic!("expected Matched, got {other:?}"),
        }

        // Importing f2 overwrites the existing epoch instead of creating a duplicate
        let s2 = store.import_paths(&[f2]).unwrap();
        assert_eq!(s2.epoch_count, 1);
        assert_eq!(s2.last_import.as_ref().unwrap().added, 0);
        assert_eq!(s2.last_import.as_ref().unwrap().replaced, 1);
        match store.lookup(&nslc, t_2020) {
            ResponseLookup::Matched(ep) => {
                assert_eq!(ep.overall_sensitivity(), 2500.0);
                assert_eq!(ep.source_file, "updated_als.resp");
            }
            other => panic!("expected overwritten Matched, got {other:?}"),
        }

        // Out-of-range timestamp reports OutOfRange
        let t_2010 = parse_iso_utc("2010-01-01T00:00:00Z").unwrap();
        assert!(matches!(
            store.lookup(&nslc, t_2010),
            ResponseLookup::OutOfRange(spans) if spans.len() == 1
        ));

        // Search query works across tokens
        let rows = store.query("tw als", 50).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cha, "HHZ");

        // Delete single epoch
        let rev2 = store.revision().unwrap();
        let s3 = store
            .delete_epoch("TW", "ALS", "10", "HHZ", rows[0].start_ms)
            .unwrap();
        assert_eq!(s3.epoch_count, 0);
        let rev3 = store.revision().unwrap();
        assert!(rev3 > rev2, "a delete grows the revision");

        // An fdsn insert adds new epochs without overwriting existing ones
        let fdsn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1" schemaVersion="1.2">
  <Network code="IU">
    <Station code="TATO">
      <Channel code="BHZ" locationCode="00" startDate="2015-01-01T00:00:00Z">
        <Response>
          <InstrumentSensitivity>
            <Value>123456.0</Value>
            <Frequency>1.0</Frequency>
            <InputUnits><Name>M/S</Name></InputUnits>
            <OutputUnits><Name>COUNTS</Name></OutputUnits>
          </InstrumentSensitivity>
        </Response>
      </Channel>
    </Station>
  </Network>
</FDSNStationXML>"#;
        let parsed = parse_stationxml_responses(fdsn_xml, "FDSN (test)").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(
            store
                .insert_epochs(parsed.clone(), ResponseOrigin::Fdsn)
                .unwrap(),
            1
        );
        // Re-inserting the same epoch as fdsn is ignored (0 rows written)
        let mut modified = parsed;
        modified[0].source_file = "FDSN (other)".into();
        assert_eq!(
            store.insert_epochs(modified, ResponseOrigin::Fdsn).unwrap(),
            0
        );
        let origin: String = store
            .store()
            .read(|c| {
                c.query_row(
                    "SELECT origin FROM response_epochs WHERE sta = 'TATO'",
                    [],
                    |r| r.get(0),
                )
                .map_err(qn_store::StoreError::from)
            })
            .unwrap();
        assert_eq!(origin, "fdsn");
        let tato = Nslc::new("IU", "TATO", "00", "BHZ");
        match store.lookup(&tato, t_2020) {
            ResponseLookup::Matched(ep) => assert_eq!(ep.source_file, "FDSN (test)"),
            other => panic!("expected FDSN StationXML Matched, got {other:?}"),
        }

        // Clear
        let rev4 = store.revision().unwrap();
        let s4 = store.clear().unwrap();
        assert_eq!(s4.epoch_count, 0);
        assert!(s4.last_import.is_none());
        assert!(
            store.revision().unwrap() > rev4,
            "a clear grows the revision"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    /// One `TW.<sta>.10.HHZ` epoch from 2012-159 (2012-06-07) on, in SEED
    /// RESP, with `gain` as its stage gain and sensitivity.
    fn one_epoch_resp(sta: &str, gain: f64) -> String {
        format!(
            "B050F03     Station:     {sta}
B050F16     Network:     TW
B052F03     Location:    10
B052F04     Channel:     HHZ
B052F22     Start date:  2012,159,00:00:00.0000
B052F23     End date:    No Ending Time
B053F03     Transfer function type:                A [Laplace Transform (Rad/sec)]
B053F04     Stage sequence number:                 1
B053F05     Response in units lookup:              M/S - Velocity in Meters per Second
B053F06     Response out units lookup:             V - Volts
B053F07     A0 normalization factor:               1.0
B053F08     Normalization frequency:               1
B053F09     Number of zeroes:                      1
B053F14     Number of poles:                       1
B053F10-13    0  0.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B053F15-18    0 -1.000000E+00  0.000000E+00  0.000000E+00  0.000000E+00
B058F03     Stage sequence number:                 1
B058F04     Gain:                                  {gain:.1}
B058F05     Frequency of gain:                     1.0
B058F03     Stage sequence number:                 0
B058F04     Sensitivity:                           {gain:.1}
B058F05     Frequency of sensitivity:              1.0
"
        )
    }

    /// A key that comes back within one import counts once as added (when
    /// it is new) and then as replaced each time, whatever file or format
    /// or code case it comes in; the last one wins. A file that fails to
    /// parse is an error, not an epoch.
    #[test]
    fn an_import_counts_a_key_repeated_within_it_as_added_once_then_replaced() {
        let tmp = std::env::temp_dir().join(format!("qn-resp-dup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let batch = tmp.join("batch");
        fs::create_dir_all(&batch).unwrap();
        let old = tmp.join("old.resp");
        fs::write(&old, one_epoch_resp("ALS", 1000.0)).unwrap();
        fs::write(batch.join("1.resp"), one_epoch_resp("ALS", 2500.0)).unwrap();
        fs::write(batch.join("2.resp"), one_epoch_resp("BBB", 10.0)).unwrap();
        fs::write(
            batch.join("3.resp"),
            one_epoch_resp("BBB", 20.0) + &one_epoch_resp("BBB", 30.0),
        )
        .unwrap();
        fs::write(
            batch.join("4.xml"),
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="tw"><Station code="bbb">
    <Channel code="hhz" locationCode="10" startDate="2012-06-07T00:00:00Z">
      <Response><InstrumentSensitivity><Value>40.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#,
        )
        .unwrap();
        fs::write(
            batch.join("5.xml"),
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XX"><Station code="BAD"></Network></FDSNStationXML>"#,
        )
        .unwrap();
        fs::write(batch.join("6.txt"), "not a response").unwrap();

        let store = ResponseStore::open_in_memory().unwrap();
        let first = store.import_paths(&[old]).unwrap();
        let stats = first.last_import.unwrap();
        assert_eq!((stats.added, stats.replaced), (1, 0));

        let summary = store.import_paths(&[batch]).unwrap();
        let stats = summary.last_import.unwrap();
        assert_eq!(stats.files_scanned, 6);
        assert_eq!(stats.added, 1, "BBB is new once");
        assert_eq!(stats.replaced, 4, "ALS once, BBB three more times");
        assert_eq!(stats.errors.len(), 1, "{:?}", stats.errors);
        assert!(stats.errors[0].starts_with("batch/5.xml: "));
        assert_eq!(summary.epoch_count, 2);

        let t_2020 = parse_iso_utc("2020-06-01T00:00:00Z").unwrap();
        match store.lookup(&Nslc::new("TW", "BBB", "10", "HHZ"), t_2020) {
            ResponseLookup::Matched(ep) => {
                assert_eq!(ep.overall_sensitivity(), 40.0);
                assert_eq!(ep.source_file, "batch/4.xml");
            }
            other => panic!("expected the last BBB epoch, got {other:?}"),
        }
        match store.lookup(&Nslc::new("TW", "ALS", "10", "HHZ"), t_2020) {
            ResponseLookup::Matched(ep) => assert_eq!(ep.overall_sensitivity(), 2500.0),
            other => panic!("expected the replaced ALS epoch, got {other:?}"),
        }

        // Importing the same batch again replaces every epoch it holds.
        let stats = store
            .import_paths(&[tmp.join("batch")])
            .unwrap()
            .last_import
            .unwrap();
        assert_eq!((stats.added, stats.replaced), (0, 5));

        let _ = fs::remove_dir_all(&tmp);
    }

    fn origin_of(store: &ResponseStore, sta: &str) -> Option<String> {
        store
            .store()
            .read(|c| {
                c.query_row(
                    "SELECT origin FROM response_epochs WHERE sta = ?1",
                    [sta],
                    |r| r.get(0),
                )
                .optional()
                .map_err(qn_store::StoreError::from)
            })
            .unwrap()
    }

    #[test]
    fn a_user_epoch_replaces_a_downloaded_one_and_a_download_never_replaces_a_user_one() {
        let xml = r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="TW"><Station code="NACB">
    <Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>500.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#;
        let store = ResponseStore::open_in_memory().unwrap();
        let downloaded = parse_stationxml_responses(xml, "FDSN (test)").unwrap();
        assert_eq!(
            store
                .insert_epochs(downloaded, ResponseOrigin::Fdsn)
                .unwrap(),
            1
        );
        assert_eq!(origin_of(&store, "NACB").as_deref(), Some("fdsn"));

        let mine = parse_stationxml_responses(xml, "mine.xml").unwrap();
        assert_eq!(store.insert_epochs(mine, ResponseOrigin::User).unwrap(), 1);
        assert_eq!(origin_of(&store, "NACB").as_deref(), Some("user"));

        // A download that adds nothing does not mark the table, so no
        // window or engine refreshes for it.
        let again = parse_stationxml_responses(xml, "FDSN (test)").unwrap();
        let changes = store.store().subscribe();
        assert_eq!(store.insert_epochs(again, ResponseOrigin::Fdsn).unwrap(), 0);
        assert_eq!(origin_of(&store, "NACB").as_deref(), Some("user"));
        while let Ok(change) = changes.try_recv() {
            assert!(!change.tables.iter().any(|t| t == RESPONSES_TABLE));
        }
        let nslc = Nslc::new("TW", "NACB", "", "HHZ");
        match store.lookup(&nslc, parse_iso_utc("2020-01-01T00:00:00Z").unwrap()) {
            ResponseLookup::Matched(ep) => assert_eq!(ep.source_file, "mine.xml"),
            other => panic!("expected the user epoch, got {other:?}"),
        }
    }

    #[test]
    fn the_free_functions_use_the_installed_store() {
        let _guard = store::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let store = ResponseStore::open_in_memory().unwrap();
        install_responses(store.clone());
        let xml = r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="TW"><Station code="FREE">
    <Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>500.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#;
        assert_eq!(import_stationxml_str(xml, "FDSN (test)").unwrap(), 1);
        assert_eq!(origin_of(&store, "FREE").as_deref(), Some("fdsn"));
        let nslc = Nslc::new("TW", "FREE", "", "HHZ");
        let t = parse_iso_utc("2020-01-01T00:00:00Z").unwrap();
        assert!(has_response_at(&nslc, t));
        assert_eq!(responses_summary().epoch_count, 1);
        let rows = query_responses("FREE", 10).unwrap();
        assert_eq!(rows.len(), 1);
        let after = delete_response_epoch("TW", "FREE", "", "HHZ", rows[0].start_ms).unwrap();
        assert_eq!(after.epoch_count, 0);
        assert!(!has_response_at(&nslc, t));
        assert_eq!(clear_responses().unwrap().epoch_count, 0);
    }

    /// One StationXML epoch of `TW.<sta>.<loc>.<cha>` from `start` (an
    /// RFC 3339 date) to `end`, with sensitivity `value`.
    fn epoch_xml(
        sta: &str,
        loc: &str,
        cha: &str,
        start: &str,
        end: Option<&str>,
        value: f64,
    ) -> String {
        let end = end.map_or_else(String::new, |e| format!(r#" endDate="{e}""#));
        format!(
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="TW"><Station code="{sta}">
    <Channel code="{cha}" locationCode="{loc}" startDate="{start}"{end}>
      <Response><InstrumentSensitivity><Value>{value}</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
        )
    }

    /// Stores the epoch [`epoch_xml`] describes in `store` as a `user` row.
    #[allow(clippy::too_many_arguments)]
    fn put(
        store: &ResponseStore,
        sta: &str,
        loc: &str,
        cha: &str,
        start: &str,
        end: Option<&str>,
        value: f64,
        label: &str,
    ) {
        let parsed =
            parse_stationxml_responses(&epoch_xml(sta, loc, cha, start, end, value), label)
                .unwrap();
        assert_eq!(
            store.insert_epochs(parsed, ResponseOrigin::User).unwrap(),
            1
        );
    }

    /// The full row of `TW.<sta>` in `store`: everything but `updated_at`.
    fn row_of(store: &ResponseStore, sta: &str) -> Option<(String, String, String, f64)> {
        store
            .store()
            .read(|c| {
                c.query_row(
                    "SELECT origin, source_file, epoch_json, sensitivity \
                     FROM response_epochs WHERE sta = ?1",
                    [sta],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(qn_store::StoreError::from)
            })
            .unwrap()
    }

    fn sensitivity_of(lookup: &ResponseLookup) -> Option<f64> {
        match lookup {
            ResponseLookup::Matched(ep) => Some(ep.overall_sensitivity()),
            _ => None,
        }
    }

    /// A temporary import never touches the saved table: the saved row of
    /// the same key stays as it was after the import, after a clear of the
    /// temporary store, and after the app-level clear (the free function
    /// the shell's command runs), and the saved store's revision never
    /// moves.
    #[test]
    fn a_temporary_import_never_changes_the_saved_table() {
        let _guard = store::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tmp = std::env::temp_dir().join(format!("qn-resp-temp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let mine = tmp.join("mine.resp");
        let theirs = tmp.join("theirs.resp");
        fs::write(&mine, one_epoch_resp("ALS", 1000.0)).unwrap();
        fs::write(&theirs, one_epoch_resp("ALS", 2500.0)).unwrap();

        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        assert!(temporary.is_temporary() && !saved.is_temporary());
        assert!(temporary.store().path().is_none(), "kept in memory");
        saved.import_paths(&[mine]).unwrap();
        let before = row_of(&saved, "ALS").expect("the saved row");
        let saved_revision = saved.revision().unwrap();
        let saved_changes = saved.store().subscribe();

        let summary = temporary
            .import_paths(std::slice::from_ref(&theirs))
            .unwrap();
        assert_eq!(summary.epoch_count, 1);
        assert_eq!(row_of(&saved, "ALS").as_ref(), Some(&before));
        assert_eq!(
            row_of(&temporary, "ALS").map(|r| r.3),
            Some(2500.0),
            "the temporary row of the same key"
        );

        temporary.clear().unwrap();
        assert_eq!(row_of(&saved, "ALS").as_ref(), Some(&before));

        install_responses(saved.clone());
        install_temporary_responses(temporary.clone());
        let summary = import_temporary_response_paths(&[theirs]).unwrap();
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (1, 1));
        let summary = clear_temporary_responses().unwrap();
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (1, 0));
        assert_eq!(row_of(&saved, "ALS").as_ref(), Some(&before));
        assert_eq!(saved.revision().unwrap(), saved_revision);
        assert!(saved_changes.try_recv().is_err(), "no saved write at all");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// Each store reports which step of the fallbacks answered.
    #[test]
    fn lookup_with_match_names_the_fallback_that_answered() {
        let store = ResponseStore::open_in_memory().unwrap();
        let start = "2018-01-01T00:00:00Z";
        put(&store, "EXA", "10", "HHZ", start, None, 1.0, "a");
        put(&store, "LOC", "00", "HHZ", start, None, 2.0, "b");
        put(&store, "ALI", "", "HH1", start, None, 3.0, "c");
        put(&store, "ALL", "00", "HH2", start, None, 4.0, "d");
        let t = parse_iso_utc("2020-01-01T00:00:00Z").unwrap();
        let level = |sta: &str, loc: &str, cha: &str| {
            store
                .lookup_with_match(&Nslc::new("TW", sta, loc, cha), t)
                .1
        };
        assert_eq!(level("EXA", "10", "HHZ"), Some(ResponseMatch::Exact));
        assert_eq!(level("LOC", "", "HHZ"), Some(ResponseMatch::Location));
        assert_eq!(level("ALI", "", "HHN"), Some(ResponseMatch::Alias));
        assert_eq!(level("ALL", "", "HHE"), Some(ResponseMatch::AliasLocation));
        assert_eq!(level("NONE", "", "HHZ"), None);
        // Spans out of range name their step too.
        let early = parse_iso_utc("2010-01-01T00:00:00Z").unwrap();
        let (lookup, level) = store.lookup_with_match(&Nslc::new("TW", "EXA", "10", "HHZ"), early);
        assert!(matches!(lookup, ResponseLookup::OutOfRange(_)));
        assert_eq!(level, Some(ResponseMatch::Exact));
        assert!(ResponseMatch::Exact < ResponseMatch::Location);
        assert!(ResponseMatch::Location < ResponseMatch::Alias);
        assert!(ResponseMatch::Alias < ResponseMatch::AliasLocation);
    }

    /// A temporary epoch beats a saved one at the same match; an exact saved
    /// one beats a temporary fallback; any match beats spans out of range;
    /// spans of both stores join, the temporary ones first; with no
    /// temporary epochs the saved lookup is unchanged.
    #[test]
    fn lookup_in_stores_prefers_the_closer_match_then_the_temporary_epoch() {
        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        let start = "2018-01-01T00:00:00Z";
        let t = parse_iso_utc("2020-01-01T00:00:00Z").unwrap();
        let find = |sta: &str, loc: &str, cha: &str| {
            lookup_in_stores(
                Some(&temporary),
                Some(&saved),
                &Nslc::new("TW", sta, loc, cha),
                t,
            )
        };

        // The same exact key in both: the temporary one.
        put(&saved, "SAME", "10", "HHZ", start, None, 1.0, "saved");
        put(&temporary, "SAME", "10", "HHZ", start, None, 2.0, "temp");
        let hit = find("SAME", "10", "HHZ");
        assert_eq!(sensitivity_of(&hit.lookup), Some(2.0));
        assert!(hit.temporary);
        assert_eq!(hit.level, Some(ResponseMatch::Exact));
        // The same fallback in both (location): the temporary one.
        let hit = find("SAME", "", "HHZ");
        assert_eq!(sensitivity_of(&hit.lookup), Some(2.0));
        assert_eq!(
            (hit.level, hit.temporary),
            (Some(ResponseMatch::Location), true)
        );

        // An exact saved epoch beats a temporary one at another location.
        put(&saved, "EXCT", "00", "HHZ", start, None, 3.0, "saved");
        put(&temporary, "EXCT", "", "HHZ", start, None, 4.0, "temp");
        let hit = find("EXCT", "00", "HHZ");
        assert_eq!(sensitivity_of(&hit.lookup), Some(3.0));
        assert_eq!(
            (hit.level, hit.temporary),
            (Some(ResponseMatch::Exact), false)
        );
        // ... and the other way round.
        let hit = find("EXCT", "", "HHZ");
        assert_eq!(sensitivity_of(&hit.lookup), Some(4.0));
        assert_eq!(
            (hit.level, hit.temporary),
            (Some(ResponseMatch::Exact), true)
        );

        // A temporary alias matches where the saved exact epoch has ended.
        put(
            &saved,
            "ENDD",
            "",
            "HHN",
            start,
            Some("2019-01-01T00:00:00Z"),
            5.0,
            "saved",
        );
        put(&temporary, "ENDD", "", "HH1", start, None, 6.0, "temp");
        let hit = find("ENDD", "", "HHN");
        assert_eq!(sensitivity_of(&hit.lookup), Some(6.0));
        assert_eq!(
            (hit.level, hit.temporary),
            (Some(ResponseMatch::Alias), true)
        );

        // Out of range in both: every span, the temporary ones first.
        put(
            &saved,
            "SPAN",
            "",
            "HHZ",
            start,
            Some("2019-01-01T00:00:00Z"),
            7.0,
            "saved",
        );
        put(
            &temporary,
            "SPAN",
            "",
            "HHZ",
            "2021-01-01T00:00:00Z",
            None,
            8.0,
            "temp",
        );
        let hit = find("SPAN", "", "HHZ");
        match &hit.lookup {
            ResponseLookup::OutOfRange(spans) => {
                let files: Vec<&str> = spans.iter().map(|s| s.source_file.as_str()).collect();
                assert_eq!(files, ["temp", "saved"]);
            }
            other => panic!("expected spans, got {other:?}"),
        }
        assert_eq!((hit.level, hit.temporary), (None, false));
        assert!(matches!(
            find("NONE", "", "HHZ").lookup,
            ResponseLookup::NotFound
        ));

        // An empty temporary store, or none: the saved store's own answer.
        temporary.clear().unwrap();
        for sta in ["SAME", "EXCT", "ENDD", "SPAN", "NONE"] {
            for (loc, cha) in [("10", "HHZ"), ("", "HHZ"), ("00", "HHZ"), ("", "HHN")] {
                let nslc = Nslc::new("TW", sta, loc, cha);
                let (own, level) = saved.lookup_with_match(&nslc, t);
                for temp in [Some(&temporary), None] {
                    let hit = lookup_in_stores(temp, Some(&saved), &nslc, t);
                    assert_eq!(format!("{:?}", hit.lookup), format!("{own:?}"));
                    assert!(!hit.temporary);
                    if matches!(own, ResponseLookup::Matched(_)) {
                        assert_eq!(hit.level, level);
                    }
                }
            }
        }
        assert!(matches!(
            lookup_in_stores(None, None, &Nslc::new("TW", "SAME", "10", "HHZ"), t).lookup,
            ResponseLookup::NotFound
        ));
    }

    /// Saving one temporary epoch, then all, writes `user` rows into the
    /// saved store with an import's replace rule (a downloaded and an
    /// imported epoch of the same key are replaced) and takes them out of
    /// the temporary store; the files they came from are not needed.
    #[test]
    fn saving_promotes_temporary_epochs_as_user_rows_and_empties_the_temporary_store() {
        let tmp = std::env::temp_dir().join(format!("qn-resp-save-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        let start = "2018-01-01T00:00:00Z";
        // AAA downloaded, BBB imported, both saved; CCC only temporary.
        let downloaded = parse_stationxml_responses(
            &epoch_xml("AAA", "", "HHZ", start, None, 1.0),
            "FDSN (test)",
        )
        .unwrap();
        assert_eq!(
            saved
                .insert_epochs(downloaded, ResponseOrigin::Fdsn)
                .unwrap(),
            1
        );
        put(&saved, "BBB", "", "HHZ", start, None, 2.0, "mine.xml");
        for (sta, value) in [("AAA", 10.0), ("BBB", 20.0), ("CCC", 30.0)] {
            let file = tmp.join(format!("{sta}.xml"));
            fs::write(&file, epoch_xml(sta, "", "HHZ", start, None, value)).unwrap();
            temporary.import_paths(&[file]).unwrap();
        }
        fs::remove_dir_all(&tmp).unwrap();
        assert_eq!(temporary.summary().epoch_count, 3);

        let changes = saved.store().subscribe();
        let row = &temporary.query("AAA", 10).unwrap()[0];
        assert!(row.temporary);
        let moved = temporary
            .promote_epoch_into(&saved, "tw", "aaa", "--", "hhz", row.start_ms)
            .unwrap();
        assert_eq!(moved, 1);
        let change = changes.try_recv().expect("saving marks the saved table");
        assert_eq!(change.tables, vec![RESPONSES_TABLE.to_string()]);
        let aaa = row_of(&saved, "AAA").unwrap();
        assert_eq!(
            (aaa.0.as_str(), aaa.1.as_str(), aaa.3),
            ("user", "AAA.xml", 10.0)
        );
        assert!(row_of(&temporary, "AAA").is_none());
        assert_eq!(temporary.summary().epoch_count, 2);
        assert_eq!(
            temporary
                .promote_epoch_into(&saved, "TW", "AAA", "", "HHZ", row.start_ms)
                .unwrap(),
            0,
            "gone from the temporary store"
        );

        assert_eq!(temporary.promote_all_into(&saved).unwrap(), 2);
        let bbb = row_of(&saved, "BBB").unwrap();
        assert_eq!((bbb.0.as_str(), bbb.3), ("user", 20.0), "replaced");
        let ccc = row_of(&saved, "CCC").unwrap();
        assert_eq!((ccc.0.as_str(), ccc.3), ("user", 30.0), "added");
        assert_eq!(temporary.summary().epoch_count, 0);
        assert_eq!(saved.summary().epoch_count, 3);
        assert!(saved.query("", 10).unwrap().iter().all(|r| !r.temporary));
        assert_eq!(
            temporary.promote_all_into(&saved).unwrap(),
            0,
            "nothing left"
        );
        assert!(saved.promote_all_into(&saved.clone()).is_err(), "one store");
    }

    /// The combined summary counts the temporary epochs beside the saved
    /// ones; its revision is the sum of both stores' revisions, so it grows
    /// with a write to either. Query rows say which store they came from.
    #[test]
    fn summary_and_query_include_and_flag_temporary_entries() {
        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        let start = "2018-01-01T00:00:00Z";
        put(&saved, "SAV", "", "HHZ", start, None, 1.0, "saved.xml");
        let (alone, revision) = combined_summary_with_revision(&saved, None);
        assert_eq!(revision, saved.revision().unwrap());
        assert_eq!((alone.epoch_count, alone.temporary_epoch_count), (1, 0));
        let (summary, before) = combined_summary_with_revision(&saved, Some(&temporary));
        assert_eq!(summary, alone);
        assert_eq!(before, revision);

        let tmp = std::env::temp_dir().join(format!("qn-resp-sum-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("two.xml");
        fs::write(
            &file,
            epoch_xml("TMA", "", "HHZ", start, None, 2.0)
                .replace("</Station>", r#"</Station><Station code="TMB"><Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z"><Response><InstrumentSensitivity><Value>3.0</Value><Frequency>1.0</Frequency><InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response></Channel><Channel code="HHN" locationCode="" startDate="2018-01-01T00:00:00Z"><Response><InstrumentSensitivity><Value>4.0</Value><Frequency>1.0</Frequency><InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response></Channel></Station>"#),
        )
        .unwrap();
        temporary.import_paths(&[file]).unwrap();
        let _ = fs::remove_dir_all(&tmp);
        let (summary, after) = combined_summary_with_revision(&saved, Some(&temporary));
        assert!(after > before, "a temporary write grows the revision");
        assert_eq!(
            after,
            saved.revision().unwrap() + temporary.revision().unwrap()
        );
        assert_eq!(
            (
                summary.station_count,
                summary.epoch_count,
                summary.temporary_station_count,
                summary.temporary_channel_count,
                summary.temporary_epoch_count,
            ),
            (1, 1, 2, 3, 3)
        );
        let stats = summary.temporary_last_import.expect("the temporary import");
        assert_eq!((stats.files_scanned, stats.added), (1, 3));
        assert!(
            summary.last_import.is_none(),
            "the saved import counts stay"
        );

        put(&saved, "SAV2", "", "HHZ", start, None, 1.0, "saved.xml");
        let (_, later) = combined_summary_with_revision(&saved, Some(&temporary));
        assert!(later > after, "a saved write grows it too");

        let temp_rows = temporary.query("tm", 10).unwrap();
        assert_eq!(temp_rows.len(), 3);
        assert!(temp_rows.iter().all(|r| r.temporary));
        let saved_rows = saved.query("", 10).unwrap();
        assert_eq!(saved_rows.len(), 2);
        assert!(saved_rows.iter().all(|r| !r.temporary));
    }

    /// The temporary free functions use the installed temporary store, and
    /// the lookups prefer it; installing a saved store again uninstalls it.
    #[test]
    fn the_temporary_free_functions_use_the_installed_temporary_store() {
        let _guard = store::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let saved = ResponseStore::open_in_memory().unwrap();
        let temporary = ResponseStore::open_temporary().unwrap();
        install_responses(saved.clone());
        assert!(
            import_temporary_response_paths(&[]).is_err(),
            "none installed"
        );
        assert!(query_temporary_responses("", 10).unwrap().is_empty());
        install_temporary_responses(temporary.clone());
        assert!(installed_temporary_responses().is_some_and(|s| s.is_temporary()));

        let tmp = std::env::temp_dir().join(format!("qn-resp-free-temp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let start = "2018-01-01T00:00:00Z";
        for sta in ["FRA", "FRB", "FRC"] {
            fs::write(
                tmp.join(format!("{sta}.xml")),
                epoch_xml(sta, "", "HHZ", start, None, 9.0),
            )
            .unwrap();
        }
        let summary = import_temporary_response_paths(std::slice::from_ref(&tmp)).unwrap();
        let _ = fs::remove_dir_all(&tmp);
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (0, 3));
        assert_eq!(summary.temporary_last_import.unwrap().added, 3);
        assert_eq!(responses_summary().temporary_epoch_count, 3);

        let t = parse_iso_utc("2020-01-01T00:00:00Z").unwrap();
        let fra = Nslc::new("TW", "FRA", "", "HHZ");
        assert!(has_response_at(&fra, t));
        let hit = lookup_response_hit(&fra, t);
        assert!(hit.temporary);
        assert_eq!(sensitivity_of(&lookup_response(&fra, t)), Some(9.0));

        let rows = query_temporary_responses("FRA", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].temporary);
        let summary =
            save_temporary_response_epoch("TW", "FRA", "", "HHZ", rows[0].start_ms).unwrap();
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (1, 2));
        assert!(!lookup_response_hit(&fra, t).temporary, "now saved");
        assert_eq!(query_responses("FRA", 10).unwrap().len(), 1);

        let frb = query_temporary_responses("FRB", 10).unwrap();
        let summary =
            delete_temporary_response_epoch("TW", "FRB", "", "HHZ", frb[0].start_ms).unwrap();
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (1, 1));
        assert!(!has_response_at(&Nslc::new("TW", "FRB", "", "HHZ"), t));

        let summary = save_temporary_responses().unwrap();
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (2, 0));
        assert_eq!(origin_of(&saved, "FRC").as_deref(), Some("user"));
        assert_eq!(clear_temporary_responses().unwrap().epoch_count, 2);

        install_responses(saved);
        assert!(installed_temporary_responses().is_none());
    }

    /// A StationXML or SeisComP document whose root carries a namespace
    /// prefix is read too.
    #[test]
    fn prefixed_xml_roots_are_read() {
        let tmp = std::env::temp_dir().join(format!("qn-resp-prefix-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("prefixed.xml");
        fs::write(
            &file,
            r#"<?xml version="1.0"?>
<fsx:FDSNStationXML xmlns:fsx="http://www.fdsn.org/xml/station/1" schemaVersion="1.1">
  <fsx:Network code="TW"><fsx:Station code="PFX">
    <fsx:Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <fsx:Response><fsx:InstrumentSensitivity><fsx:Value>42.0</fsx:Value>
        <fsx:Frequency>1.0</fsx:Frequency>
        <fsx:InputUnits><fsx:Name>M/S</fsx:Name></fsx:InputUnits></fsx:InstrumentSensitivity></fsx:Response>
    </fsx:Channel>
  </fsx:Station></fsx:Network>
</fsx:FDSNStationXML>"#,
        )
        .unwrap();
        let eps = parse_response_file(&file, "prefixed.xml").unwrap();
        let _ = fs::remove_dir_all(&tmp);
        assert_eq!(eps.len(), 1);
        assert_eq!(eps[0].overall_sensitivity(), 42.0);
        assert!(is_seiscomp_xml(
            r#"<sc:seiscomp xmlns:sc="http://geofon.gfz-potsdam.de/ns/seiscomp3-schema/0.10">"#
        ));
        // A head cut inside a character is cut before it.
        let text = format!("{}響", "a".repeat(1023));
        assert_eq!(text_head(&text, 1024).len(), 1023);
    }

    #[test]
    fn smoke_test_real_reference_response_files_if_present() {
        let sc = Path::new("/Users/yuyu1015/Downloads/Telegram Desktop/seiscomp_xml.xml");
        if sc.is_file() {
            let text = fs::read_to_string(sc).unwrap();
            let eps = parse_seiscomp_xml(&text, "seiscomp_xml.xml").unwrap();
            assert_eq!(eps.len(), 6, "expected 6 streams in seiscomp_xml.xml");
            for ep in &eps {
                let h = qn_dsp::eval_response(ep, &[1.0, 4.5], qn_dsp::GroundMotion::Acceleration)
                    .expect("eval_response on seiscomp_xml stream");
                assert!(h[1].norm() > 0.0 && h[1].norm().is_finite());
            }
        }
        for dir in [
            "/Users/yuyu1015/Documents/GitHub/gdms-server/Resp_CWASN",
            "/Users/yuyu1015/Documents/GitHub/gdms-server/Resp_TSMIP",
        ] {
            let p = Path::new(dir);
            if p.is_dir() {
                let mut files: Vec<PathBuf> = fs::read_dir(p)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|f| f.is_file())
                    .collect();
                files.sort();
                assert!(files.len() > 10, "expected files in {dir}");
                for f in files.iter().take(10) {
                    let text = fs::read_to_string(f).unwrap();
                    let name = f.file_name().unwrap().to_string_lossy();
                    let eps = parse_seed_resp(&text, &name).unwrap();
                    assert!(!eps.is_empty(), "empty epochs in {name}");
                    let h = qn_dsp::eval_response(
                        &eps[0],
                        &[1.0, 5.0],
                        qn_dsp::GroundMotion::Acceleration,
                    )
                    .expect("eval_response on real RESP");
                    assert!(h[0].norm() > 0.0 && h[0].norm().is_finite());
                }
            }
        }
    }
}
