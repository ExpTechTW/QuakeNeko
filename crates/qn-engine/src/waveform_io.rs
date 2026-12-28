//! Multi-format seismic waveform file reader for File mode.
//!
//! Supports standard seismological binary and text formats with content-based
//! auto-detection:
//! - MiniSEED 2 & 3 (`.mseed`, `.miniseed`, `.seed`, `.ms`)
//! - SAC Binary, both little- and big-endian (`.sac`)
//! - SAC Alpha ASCII (`.sac`, `.saca`, `.asc`)
//! - SEG-Y (IBM & IEEE float, int16/int32/int8) & Seismic Unix (`.sgy`, `.segy`, `.su`)
//! - ObsPy / IRIS ASCII `SLIST` & `TSPAIR` (`TIMESERIES ...` headers)
//! - JMA Strong-Motion CSV (`data.jma.go.jp`, UTF-8 / Shift_JIS / EUC-JP, 1990s–present variants)
//! - NIED K-NET / KiK-net CSV (`#K-NET CSV`, 3-C & 6-C)
//! - CWA / GDMS / TSMIP ASCII text (key-value headers + 1-C or 3-C tables)
//! - Generic CSV / TSV / whitespace-delimited numeric ASCII (`.csv`, `.tsv`, `.txt`)

use std::borrow::Cow;
use std::path::Path;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use qn_core::{ChannelInfo, Epoch, Nslc, Paz, ResponseUnits, Station, Trace};

use crate::stations::tsmip_code;

/// Result of decoding one local waveform file.
#[derive(Clone, Debug)]
pub struct LoadedWaveforms {
    pub format: &'static str,
    pub traces: Vec<Trace>,
    /// Optional station coordinates decoded from file headers (e.g. SAC `STLA`/`STLO`, TXT metadata).
    pub stations: Vec<Station>,
}

/// Auto-detects and decodes any supported seismic waveform file.
pub fn read_waveform_file(path: &Path, bytes: &[u8]) -> Result<LoadedWaveforms, String> {
    if bytes.is_empty() {
        return Err("file is empty".into());
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    // 1. MiniSEED (try first when extension suggests it or magic looks like MiniSEED 2/3).
    let mseed_tried = matches!(
        ext.as_str(),
        "mseed" | "miniseed" | "seed" | "ms" | "mseed2" | "mseed3"
    ) || looks_like_mseed(bytes);
    if mseed_tried {
        if let Ok(traces) = qn_mseed::read_traces_packed(bytes)
            && !traces.is_empty()
        {
            return Ok(LoadedWaveforms {
                format: "MiniSEED",
                traces,
                stations: Vec::new(),
            });
        }
        if matches!(ext.as_str(), "mseed" | "miniseed" | "seed" | "ms") {
            return Err("MiniSEED decode failed or no waveform records".into());
        }
    }

    // 2. SAC Binary (LE or BE) — exact 632-byte header + NVHDR == 6 + NPTS * 4 check.
    if let Some(loaded) = try_read_sac_binary(path, bytes) {
        return Ok(loaded);
    }

    // 3. SEG-Y (3600-byte file header + traces) & Seismic Unix (headerless 240-byte trace headers).
    if matches!(ext.as_str(), "sgy" | "segy") {
        return read_segy(path, bytes);
    }
    if ext == "su" {
        return read_su(path, bytes);
    }
    if !matches!(ext.as_str(), "csv" | "tsv" | "txt" | "asc" | "ascii")
        && let Ok(loaded) = read_segy(path, bytes)
    {
        return Ok(loaded);
    }

    // 4. Text-based seismic formats (JMA CSV, NIED CSV, ObsPy SLIST/TSPAIR, SAC Alpha, CWA/GDMS TXT, CSV/TSV/ASCII).
    if let Some(text) = decode_text_bytes(bytes) {
        if let Some(loaded) = try_read_jma_csv(path, &text) {
            return Ok(loaded);
        }
        if let Some(loaded) = try_read_nied_csv(path, &text) {
            return Ok(loaded);
        }
        if let Some(loaded) = try_read_obspy_ascii(path, &text) {
            return Ok(loaded);
        }
        if let Some(loaded) = try_read_sac_alpha(path, &text) {
            return Ok(loaded);
        }
        if let Some(loaded) = try_read_structured_text(path, &text) {
            return Ok(loaded);
        }
    }

    // 5. Fallback: try MiniSEED even with non-standard extension (unless
    // step 1 already did, with the same answer), then SU.
    if !mseed_tried
        && let Ok(traces) = qn_mseed::read_traces_packed(bytes)
        && !traces.is_empty()
    {
        return Ok(LoadedWaveforms {
            format: "MiniSEED",
            traces,
            stations: Vec::new(),
        });
    }
    if let Ok(loaded) = read_su(path, bytes) {
        return Ok(loaded);
    }

    Err(format!(
        "unsupported or unrecognized waveform format (.{})",
        if ext.is_empty() { "unknown" } else { &ext }
    ))
}

fn looks_like_mseed(bytes: &[u8]) -> bool {
    if bytes.len() >= 4 && &bytes[0..2] == b"MS" && bytes[2] == 3 {
        return true;
    }
    // MiniSEED 2 fixed header: 6 ASCII digits followed by D/R/Q/M and space.
    bytes.len() >= 48
        && bytes[0..6].iter().all(u8::is_ascii_digit)
        && matches!(bytes[6], b'D' | b'R' | b'Q' | b'M')
        && bytes[7] == b' '
}

// ---------------------------------------------------------------------------
// Filename NSLC inference
// ---------------------------------------------------------------------------

/// Infers `(net, sta, loc, cha)` from filenames like:
/// - `TW.NACB..BHZ.sac` / `TW.NACB.00.HHZ.txt`
/// - `TW_NACB_00_BHZ.asc`
/// - `TW.NACB.BHZ.sac`
/// - `NACB.BHZ.txt`
/// - `demo.txt` -> `XX.DEMO..BHZ`
/// - `TAP002.txt` (a TSMIP station's older code) -> `TW.A002..HLZ`
fn infer_nslc_from_path(path: &Path) -> Nslc {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("FILE")
        .trim();
    // Strip trailing format suffixes when double-dotted (e.g. `TW.NACB..BHZ.sac.txt`).
    let clean = stem.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());

    // Six characters: cut to five, neighbouring stations would become one.
    if let Some(sta) = tsmip_code(&clean.to_ascii_uppercase()) {
        return Nslc::new("TW", sta, "", "HLZ");
    }
    for sep in ['.', '_'] {
        let parts: Vec<&str> = clean.split(sep).collect();
        if parts.len() == 4
            && is_code(parts[0], 1, 2)
            && is_code(parts[1], 1, 5)
            && parts[2].len() <= 2
            && parts[2].bytes().all(|b| b.is_ascii_alphanumeric())
            && is_code(parts[3], 1, 3)
        {
            return Nslc::new(
                &parts[0].to_ascii_uppercase(),
                &parts[1].to_ascii_uppercase(),
                &parts[2].to_ascii_uppercase(),
                &parts[3].to_ascii_uppercase(),
            );
        }
        if parts.len() == 3
            && is_code(parts[0], 1, 2)
            && is_code(parts[1], 1, 5)
            && is_code(parts[2], 3, 3)
        {
            return Nslc::new(
                &parts[0].to_ascii_uppercase(),
                &parts[1].to_ascii_uppercase(),
                "",
                &parts[2].to_ascii_uppercase(),
            );
        }
        if parts.len() == 2 && is_code(parts[0], 2, 5) && is_code(parts[1], 3, 3) {
            return Nslc::new(
                "XX",
                &parts[0].to_ascii_uppercase(),
                "",
                &parts[1].to_ascii_uppercase(),
            );
        }
    }

    let sta: String = clean
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(5)
        .collect::<String>()
        .to_ascii_uppercase();
    let sta = if sta.is_empty() { "FILE".into() } else { sta };
    Nslc::new("XX", &sta, "", "BHZ")
}

fn is_code(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

// ---------------------------------------------------------------------------
// SAC Binary (LE & BE) and SAC Alpha
// ---------------------------------------------------------------------------

const SAC_HEADER_BYTES: usize = 632;
const SAC_UNDEF_F: f32 = -12345.0;
#[cfg(test)]
const SAC_UNDEF_I: i32 = -12345;

fn is_sac_f_defined(v: f32) -> bool {
    v.is_finite() && (v - SAC_UNDEF_F).abs() > 0.5
}

fn sac_clean_str(raw: &str) -> Option<String> {
    let s = raw.trim().trim_matches('\0').trim();
    if s.is_empty() || s.eq_ignore_ascii_case("-12345") || s == "-12345  " {
        None
    } else {
        Some(s.to_ascii_uppercase())
    }
}

fn sac_epoch(
    nzyear: i32,
    nzjday: i32,
    nzhour: i32,
    nzmin: i32,
    nzsec: i32,
    nzmsec: i32,
    b: f32,
) -> Epoch {
    let base = if nzyear >= 1900 && (1..=366).contains(&nzjday) {
        NaiveDate::from_yo_opt(nzyear, nzjday as u32)
            .and_then(|d| {
                let h = nzhour.clamp(0, 23) as u32;
                let m = nzmin.clamp(0, 59) as u32;
                let s = nzsec.clamp(0, 59) as u32;
                let ms = nzmsec.clamp(0, 999) as u32;
                d.and_hms_milli_opt(h, m, s, ms)
            })
            .map(|dt| Utc.from_utc_datetime(&dt).timestamp_millis() as f64 / 1000.0)
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let offset = if is_sac_f_defined(b) {
        f64::from(b)
    } else {
        0.0
    };
    base + offset
}

fn try_read_sac_binary(path: &Path, bytes: &[u8]) -> Option<LoadedWaveforms> {
    if bytes.len() <= SAC_HEADER_BYTES {
        return None;
    }
    let payload_bytes = bytes.len() - SAC_HEADER_BYTES;
    if !payload_bytes.is_multiple_of(4) {
        return None;
    }

    // NVHDR is int word 6 (overall word 76, byte offset 304).
    let nvhdr_le = i32::from_le_bytes(bytes[304..308].try_into().ok()?);
    let nvhdr_be = i32::from_be_bytes(bytes[304..308].try_into().ok()?);
    let little_endian = if nvhdr_le == 6 {
        true
    } else if nvhdr_be == 6 {
        false
    } else {
        return None;
    };

    let read_f32 = |word: usize| -> f32 {
        let off = word * 4;
        let b: [u8; 4] = bytes[off..off + 4].try_into().unwrap();
        if little_endian {
            f32::from_le_bytes(b)
        } else {
            f32::from_be_bytes(b)
        }
    };
    let read_i32 = |word: usize| -> i32 {
        let off = (70 + word) * 4;
        let b: [u8; 4] = bytes[off..off + 4].try_into().unwrap();
        if little_endian {
            i32::from_le_bytes(b)
        } else {
            i32::from_be_bytes(b)
        }
    };
    let read_str = |byte_off: usize, len: usize| -> Option<String> {
        let raw = std::str::from_utf8(&bytes[byte_off..byte_off + len]).ok()?;
        sac_clean_str(raw)
    };

    let npts = read_i32(9); // word 79
    if npts <= 0 || (npts as usize) * 4 != payload_bytes {
        return None;
    }
    let delta = read_f32(0);
    if !(is_sac_f_defined(delta) && delta > 0.0) {
        return None;
    }
    let rate = 1.0 / f64::from(delta);
    let b = read_f32(5);
    let stla = read_f32(31);
    let stlo = read_f32(32);
    let stel = read_f32(33);

    let start = sac_epoch(
        read_i32(0),
        read_i32(1),
        read_i32(2),
        read_i32(3),
        read_i32(4),
        read_i32(5),
        b,
    );

    let fallback = infer_nslc_from_path(path);
    // String header starts at byte 440:
    // 440..448 KSTNM (8), 448..464 KEVNM (16), 464..472 KHOLE (8), ...,
    // 600..608 KCMPNM (8), 608..616 KNETWK (8)
    let sta = read_str(440, 8).unwrap_or(fallback.sta);
    let loc = read_str(464, 8).unwrap_or(fallback.loc);
    let cha = read_str(600, 8).unwrap_or(fallback.cha);
    let net = read_str(608, 8).unwrap_or(fallback.net);
    let nslc = Nslc::new(&net, &sta, &loc, &cha);

    let data: Vec<f32> = bytes[SAC_HEADER_BYTES..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| {
            if little_endian {
                f32::from_le_bytes(*c)
            } else {
                f32::from_be_bytes(*c)
            }
        })
        .collect();

    let stations = sac_station(&nslc, stla, stlo, stel);
    Some(LoadedWaveforms {
        format: "SAC",
        traces: vec![Trace::new(nslc, start, rate, data)],
        stations,
    })
}

/// The station a SAC header's `STLA`, `STLO` and `STEL` give (elevation 0 m
/// when undefined), when both coordinates are defined and in range.
fn sac_station(nslc: &Nslc, stla: f32, stlo: f32, stel: f32) -> Vec<Station> {
    let placed = is_sac_f_defined(stla)
        && is_sac_f_defined(stlo)
        && (-90.0..=90.0).contains(&stla)
        && (-180.0..=180.0).contains(&stlo);
    if !placed {
        return Vec::new();
    }
    let elev_m = if is_sac_f_defined(stel) {
        f64::from(stel)
    } else {
        0.0
    };
    vec![Station::new(
        &nslc.net,
        &nslc.sta,
        f64::from(stla),
        f64::from(stlo),
        elev_m,
    )]
}

fn try_read_sac_alpha(path: &Path, text: &str) -> Option<LoadedWaveforms> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 31 {
        return None;
    }
    // 14 float lines (5 floats each = 70), 8 int lines (5 ints each = 40), 8 string lines.
    let mut floats = Vec::with_capacity(70);
    for line in &lines[0..14] {
        let vals: Option<Vec<f32>> = line.split_whitespace().map(|t| t.parse().ok()).collect();
        let vals = vals?;
        if vals.len() != 5 {
            return None;
        }
        floats.extend(vals);
    }
    let mut ints = Vec::with_capacity(40);
    for line in &lines[14..22] {
        let vals: Option<Vec<i32>> = line.split_whitespace().map(|t| t.parse().ok()).collect();
        let vals = vals?;
        if vals.len() != 5 {
            return None;
        }
        ints.extend(vals);
    }
    if ints[6] != 6 {
        return None;
    }
    let npts = ints[9];
    let delta = floats[0];
    if npts <= 0 || !(is_sac_f_defined(delta) && delta > 0.0) {
        return None;
    }

    let mut data = Vec::with_capacity(npts as usize);
    for line in &lines[30..] {
        for tok in line.split_whitespace() {
            if let Ok(v) = tok.parse::<f32>() {
                data.push(v);
            }
        }
    }
    if data.is_empty() {
        return None;
    }

    let fallback = infer_nslc_from_path(path);
    let field = |line_idx: usize, start: usize, len: usize| -> Option<String> {
        let line = lines.get(line_idx)?;
        let bytes = line.as_bytes();
        if start >= bytes.len() {
            return None;
        }
        let end = (start + len).min(bytes.len());
        sac_clean_str(std::str::from_utf8(&bytes[start..end]).ok()?)
    };
    let sta = field(22, 0, 8).unwrap_or(fallback.sta);
    let loc = field(23, 0, 8).unwrap_or(fallback.loc);
    let cha = field(29, 0, 8).unwrap_or(fallback.cha);
    let net = field(29, 8, 8).unwrap_or(fallback.net);
    let nslc = Nslc::new(&net, &sta, &loc, &cha);
    let start = sac_epoch(
        ints[0], ints[1], ints[2], ints[3], ints[4], ints[5], floats[5],
    );
    let rate = 1.0 / f64::from(delta);

    let stations = sac_station(&nslc, floats[31], floats[32], floats[33]);
    Some(LoadedWaveforms {
        format: "SAC Alpha",
        traces: vec![Trace::new(nslc, start, rate, data)],
        stations,
    })
}

// ---------------------------------------------------------------------------
// SEG-Y and Seismic Unix (SU)
// ---------------------------------------------------------------------------

fn ibm_to_f32(bits: u32) -> f32 {
    if bits == 0 {
        return 0.0;
    }
    let sign = if (bits >> 31) != 0 { -1.0_f64 } else { 1.0_f64 };
    let exp = ((bits >> 24) & 0x7F) as i32 - 64;
    let frac = (bits & 0x00FF_FFFF) as f64 / 16_777_216.0;
    (sign * frac * 16.0_f64.powi(exp)) as f32
}

fn segy_u16(b: &[u8], off: usize, be: bool) -> u16 {
    let arr: [u8; 2] = b[off..off + 2].try_into().unwrap();
    if be {
        u16::from_be_bytes(arr)
    } else {
        u16::from_le_bytes(arr)
    }
}

fn segy_i16(b: &[u8], off: usize, be: bool) -> i16 {
    let arr: [u8; 2] = b[off..off + 2].try_into().unwrap();
    if be {
        i16::from_be_bytes(arr)
    } else {
        i16::from_le_bytes(arr)
    }
}

fn segy_trace_epoch(hdr: &[u8], be: bool) -> Epoch {
    let mut year = i32::from(segy_i16(hdr, 156, be));
    let jday = i32::from(segy_i16(hdr, 158, be));
    let hour = i32::from(segy_i16(hdr, 160, be));
    let min = i32::from(segy_i16(hdr, 162, be));
    let sec = i32::from(segy_i16(hdr, 164, be));
    if (1..=99).contains(&year) {
        year += if year >= 70 { 1900 } else { 2000 };
    }
    if year >= 1900 && (1..=366).contains(&jday) {
        sac_epoch(year, jday, hour, min, sec, 0, 0.0)
    } else {
        0.0
    }
}

fn decode_segy_samples(raw: &[u8], fmt: u16, be: bool) -> Result<Vec<f32>, String> {
    match fmt {
        1 => Ok(raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                let u = if be {
                    u32::from_be_bytes(*c)
                } else {
                    u32::from_le_bytes(*c)
                };
                ibm_to_f32(u)
            })
            .collect()),
        2 => Ok(raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                let v = if be {
                    i32::from_be_bytes(*c)
                } else {
                    i32::from_le_bytes(*c)
                };
                v as f32
            })
            .collect()),
        3 => Ok(raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                let v = if be {
                    i16::from_be_bytes(*c)
                } else {
                    i16::from_le_bytes(*c)
                };
                f32::from(v)
            })
            .collect()),
        5 => Ok(raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                if be {
                    f32::from_be_bytes(*c)
                } else {
                    f32::from_le_bytes(*c)
                }
            })
            .collect()),
        8 => Ok(raw.iter().map(|&b| f32::from(b as i8)).collect()),
        other => Err(format!("unsupported SEG-Y data sample format {other}")),
    }
}

fn segy_bytes_per_sample(fmt: u16) -> Option<usize> {
    match fmt {
        1 | 2 | 5 => Some(4),
        3 => Some(2),
        8 => Some(1),
        _ => None,
    }
}

fn read_segy(path: &Path, bytes: &[u8]) -> Result<LoadedWaveforms, String> {
    if bytes.len() < 3600 + 240 {
        return Err("SEG-Y file too short".into());
    }
    let bin = &bytes[3200..3600];
    let fmt_be = segy_u16(bin, 24, true);
    let fmt_le = segy_u16(bin, 24, false);
    let (be, fmt) = if segy_bytes_per_sample(fmt_be).is_some() {
        (true, fmt_be)
    } else if segy_bytes_per_sample(fmt_le).is_some() {
        (false, fmt_le)
    } else {
        return Err("invalid SEG-Y binary header".into());
    };
    let bps = segy_bytes_per_sample(fmt).unwrap();
    let bin_dt_us = segy_u16(bin, 16, be);
    let bin_ns = segy_u16(bin, 20, be) as usize;

    let base_nslc = infer_nslc_from_path(path);
    let (traces, _) = walk_segy_traces(bytes, 3600, be, fmt, bps, (bin_ns, bin_dt_us), &base_nslc)?;
    if traces.is_empty() {
        return Err("SEG-Y contains no valid traces".into());
    }
    Ok(LoadedWaveforms {
        format: "SEG-Y",
        traces,
        stations: Vec::new(),
    })
}

fn read_su(path: &Path, bytes: &[u8]) -> Result<LoadedWaveforms, String> {
    if bytes.len() <= 240 {
        return Err("SU file too short".into());
    }
    let base_nslc = infer_nslc_from_path(path);
    // SU has no binary header to fall back on, holds IEEE floats only, and
    // must end exactly after its last trace.
    let try_endian = |be: bool| -> Option<Vec<Trace>> {
        let (traces, end) = walk_segy_traces(bytes, 0, be, 5, 4, (0, 0), &base_nslc).ok()?;
        (end == bytes.len() && !traces.is_empty()).then_some(traces)
    };
    let traces = try_endian(false)
        .or_else(|| try_endian(true))
        .ok_or_else(|| "invalid Seismic Unix (SU) trace headers".to_string())?;
    Ok(LoadedWaveforms {
        format: "SU",
        traces,
        stations: Vec::new(),
    })
}

/// Walks SEG-Y trace headers from byte `off`: each 240-byte header, then
/// its `ns` samples of format `fmt` (`bps` bytes each). A header's zero
/// sample count or interval (µs) takes `fallback`'s; the walk stops at a
/// header still without one, or at a trace that runs past the end. Returns
/// the traces, named from `base` by index, and the offset it stopped at.
fn walk_segy_traces(
    bytes: &[u8],
    mut off: usize,
    be: bool,
    fmt: u16,
    bps: usize,
    fallback: (usize, u16),
    base: &Nslc,
) -> Result<(Vec<Trace>, usize), String> {
    let mut traces = Vec::new();
    while off + 240 <= bytes.len() {
        let hdr = &bytes[off..off + 240];
        let mut ns = segy_u16(hdr, 114, be) as usize;
        if ns == 0 {
            ns = fallback.0;
        }
        let mut dt_us = segy_u16(hdr, 116, be);
        if dt_us == 0 {
            dt_us = fallback.1;
        }
        if ns == 0 || dt_us == 0 {
            break;
        }
        let data_bytes = ns * bps;
        let data_start = off + 240;
        if data_start + data_bytes > bytes.len() {
            break;
        }
        let samples = decode_segy_samples(&bytes[data_start..data_start + data_bytes], fmt, be)?;
        let rate = 1_000_000.0 / f64::from(dt_us);
        let start = segy_trace_epoch(hdr, be);
        let nslc = trace_nslc_for_index(base, traces.len());
        traces.push(Trace::new(nslc, start, rate, samples));
        off = data_start + data_bytes;
    }
    Ok((traces, off))
}

fn trace_nslc_for_index(base: &Nslc, idx: usize) -> Nslc {
    if idx == 0 {
        return base.clone();
    }
    let cha = match idx {
        1 => replace_component(&base.cha, 'N'),
        2 => replace_component(&base.cha, 'E'),
        _ => base.cha.clone(),
    };
    let sta = if idx >= 3 {
        format!("{}{}", &base.sta[..base.sta.len().min(3)], idx + 1)
    } else {
        base.sta.clone()
    };
    Nslc::new(&base.net, &sta, &base.loc, &cha)
}

fn replace_component(cha: &str, comp: char) -> String {
    if cha.len() >= 2 {
        format!("{}{}", &cha[..cha.len() - 1], comp)
    } else {
        format!("BH{comp}")
    }
}

// ---------------------------------------------------------------------------
// ObsPy / IRIS ASCII (SLIST & TSPAIR)
// ---------------------------------------------------------------------------

fn try_read_obspy_ascii(path: &Path, text: &str) -> Option<LoadedWaveforms> {
    if !text
        .lines()
        .any(|l| l.trim_start().starts_with("TIMESERIES "))
    {
        return None;
    }
    let fallback = infer_nslc_from_path(path);
    let mut traces = Vec::new();
    let mut current_nslc: Option<Nslc> = None;
    let mut current_rate = 100.0;
    let mut current_start = 0.0;
    let mut is_tspair = false;
    let mut current_data: Vec<f32> = Vec::new();

    let flush = |traces: &mut Vec<Trace>,
                 nslc: &mut Option<Nslc>,
                 start: f64,
                 rate: f64,
                 data: &mut Vec<f32>| {
        if let Some(id) = nslc.take()
            && !data.is_empty()
            && rate.is_finite()
            && rate > 0.0
        {
            traces.push(Trace::new(id, start, rate, std::mem::take(data)));
        } else {
            data.clear();
        }
    };

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("TIMESERIES ") {
            flush(
                &mut traces,
                &mut current_nslc,
                current_start,
                current_rate,
                &mut current_data,
            );
            let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
            let id_tok = parts.first().copied().unwrap_or("");
            let id_parts: Vec<&str> = id_tok.split('_').collect();
            current_nslc = Some(if id_parts.len() >= 4 {
                Nslc::new(
                    &id_parts[0].to_ascii_uppercase(),
                    &id_parts[1].to_ascii_uppercase(),
                    &id_parts[2].to_ascii_uppercase(),
                    &id_parts[3].to_ascii_uppercase(),
                )
            } else {
                fallback.clone()
            });
            current_rate = 100.0;
            current_start = 0.0;
            is_tspair = false;
            for p in parts.iter().skip(1) {
                let lower = p.to_ascii_lowercase();
                if let Some(num) = lower.strip_suffix(" sps")
                    && let Ok(r) = num.trim().parse::<f64>()
                    && r > 0.0
                {
                    current_rate = r;
                } else if lower == "tspair" {
                    is_tspair = true;
                } else if lower == "slist" {
                    is_tspair = false;
                } else if let Some(ep) = parse_timestamp(p) {
                    current_start = ep;
                }
            }
            continue;
        }
        if current_nslc.is_none() {
            continue;
        }
        if is_tspair {
            let mut toks = line.split_whitespace();
            let ts = toks.next();
            let val = toks.next().and_then(|v| v.parse::<f32>().ok());
            if let Some(v) = val {
                if current_data.is_empty()
                    && current_start == 0.0
                    && let Some(t) = ts.and_then(parse_timestamp)
                {
                    current_start = t;
                }
                current_data.push(v);
            }
        } else {
            for tok in line.split_whitespace() {
                if let Ok(v) = tok.parse::<f32>() {
                    current_data.push(v);
                }
            }
        }
    }
    flush(
        &mut traces,
        &mut current_nslc,
        current_start,
        current_rate,
        &mut current_data,
    );
    (!traces.is_empty()).then_some(LoadedWaveforms {
        format: "ASCII",
        traces,
        stations: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Text Encoding Decoder (UTF-8 / UTF-16 / Shift_JIS / EUC-JP)
// ---------------------------------------------------------------------------

/// Decodes raw file bytes as text, handling UTF-8 (with/without BOM),
/// UTF-16 LE/BE, Shift_JIS / CP932 (standard for JMA kyoshin CSV files),
/// and EUC-JP. Returns `None` for binary files containing NUL bytes. UTF-8
/// text is borrowed, not copied.
fn decode_text_bytes(bytes: &[u8]) -> Option<Cow<'_, str>> {
    if bytes.is_empty() {
        return None;
    }
    // UTF-8 BOM
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest).ok().map(Cow::Borrowed);
    }
    // UTF-16 LE / BE BOM
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return Some(cow);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return Some(cow);
    }
    // Reject obvious binary payloads (MiniSEED, SAC, SEG-Y, SU, etc.) that contain NUL bytes.
    let probe_len = bytes.len().min(4096);
    if bytes[..probe_len].contains(&0) {
        return None;
    }
    // Strict UTF-8 first.
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(Cow::Borrowed(s));
    }
    // Fallback for Japanese strong-motion CSV archives: Shift_JIS / CP932 vs EUC-JP.
    let (sjis, _, sjis_had_err) = encoding_rs::SHIFT_JIS.decode(bytes);
    if !sjis_had_err {
        return Some(sjis);
    }
    let (euc, _, euc_had_err) = encoding_rs::EUC_JP.decode(bytes);
    if !euc_had_err {
        return Some(euc);
    }
    let sjis_rep = sjis.chars().filter(|&c| c == '\u{FFFD}').count();
    let euc_rep = euc.chars().filter(|&c| c == '\u{FFFD}').count();
    if sjis_rep <= euc_rep {
        Some(sjis)
    } else {
        Some(euc)
    }
}

// ---------------------------------------------------------------------------
// Pre-calibrated Acceleration Channel Metadata (1 count = 1 gal = 0.01 m/s^2)
// ---------------------------------------------------------------------------

/// Builds a `ChannelInfo` carrying a flat unity-gal acceleration response
/// (`sensitivity = 100.0 counts / (m/s²)`, i.e. `1.0 count = 1.0 gal`) so
/// pre-calibrated strong-motion CSV files (JMA / NIED) analyze directly
/// without requiring external RESP files.
fn precalibrated_gal_channel(
    loc: &str,
    cha: &str,
    rate: f64,
    azimuth: f64,
    dip: f64,
) -> ChannelInfo {
    ChannelInfo {
        loc: loc.to_string(),
        cha: cha.to_string(),
        rate,
        azimuth,
        dip,
        depth_m: 0.0,
        start: None,
        end: None,
        sensitivity: Some(100.0),
        sensitivity_freq: Some(1.0),
        units: ResponseUnits::Acceleration,
        paz: Some(Paz {
            zeros: Vec::new(),
            poles: Vec::new(),
            normalization: 1.0,
            normalization_freq: 1.0,
            sensitivity: 100.0,
            sensitivity_freq: 1.0,
            input_units: ResponseUnits::Acceleration,
            hertz: false,
        }),
    }
}

// ---------------------------------------------------------------------------
// JMA Strong-Motion CSV (`data.jma.go.jp/eqev/data/kyoshin/jishin/index.html`)
// ---------------------------------------------------------------------------

const JST_OFFSET_S: f64 = 9.0 * 3600.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JmaCol {
    Time,
    Ns,
    Ew,
    Ud,
}

fn normalize_jma_line(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.trim_start_matches('\u{feff}').chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        s.push(mapped);
    }
    // Strip Excel/export trailing comma padding (e.g. `LAT.= 37.2871,,,,,,,`).
    let trimmed = s.trim().trim_end_matches(',').trim();
    // Unwrap a single outer CSV quote if the entire header line was quoted.
    if trimmed.len() >= 2
        && trimmed.starts_with('"')
        && trimmed.ends_with('"')
        && !trimmed[1..trimmed.len() - 1].contains('"')
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_jma_component_token(raw: &str) -> Option<JmaCol> {
    let clean = raw
        .trim()
        .trim_matches('"')
        .to_ascii_uppercase()
        .replace([' ', '-', '_', '(', ')'], "");
    match clean.as_str() {
        "NS" | "N" | "NORTH" | "HNN" | "HLN" | "N-S" | "南北" | "南北成分" => {
            Some(JmaCol::Ns)
        }
        "EW" | "E" | "EAST" | "HNE" | "HLE" | "E-W" | "東西" | "東西成分" => Some(JmaCol::Ew),
        "UD" | "UP" | "U" | "Z" | "V" | "VERT" | "VERTICAL" | "HNZ" | "HLZ" | "U-D" | "上下"
        | "上下成分" => Some(JmaCol::Ud),
        "TIME" | "T" | "SEC" | "S" | "SECONDS" | "RELATIVETIME" | "RELATIVETIMES" | "時刻"
        | "時間" | "経過時間" | "経過時間S" => Some(JmaCol::Time),
        _ => {
            if clean.starts_with("NS") || clean.starts_with("南北") {
                Some(JmaCol::Ns)
            } else if clean.starts_with("EW") || clean.starts_with("東西") {
                Some(JmaCol::Ew)
            } else if clean.starts_with("UD")
                || clean.starts_with("UP")
                || clean.starts_with("上下")
            {
                Some(JmaCol::Ud)
            } else if clean.starts_with("TIME") || clean.starts_with("RELATIVETIME") {
                Some(JmaCol::Time)
            } else {
                None
            }
        }
    }
}

fn parse_jma_component_header(line: &str) -> Option<Vec<JmaCol>> {
    let tokens = split_row(line);
    if tokens.is_empty() || tokens.len() > 8 {
        return None;
    }
    let mut cols = Vec::with_capacity(tokens.len());
    let mut has_axis = false;
    for tok in &tokens {
        let col = parse_jma_component_token(tok)?;
        if matches!(col, JmaCol::Ns | JmaCol::Ew | JmaCol::Ud) {
            has_axis = true;
        }
        cols.push(col);
    }
    has_axis.then_some(cols)
}

fn parse_jma_unit_to_gal(raw: &str) -> f64 {
    let u = raw.to_ascii_lowercase().replace([' ', '\t'], "");
    if u.contains("mgal") || u.contains("0.001gal") || u.contains("10^-3gal") {
        0.001
    } else if u.contains("gal")
        || u.contains("cm/s")
        || u.contains("cm/sec")
        || u.contains("10^-2m/s")
        || u.contains("10**-2m/s")
    {
        1.0
    } else if u.contains("mm/s") || u.contains("mm/sec") {
        0.1
    } else if u.contains("m/s") || u.contains("m/sec") {
        100.0
    } else if u == "g" || u.starts_with("g(") {
        980.665
    } else {
        1.0
    }
}

fn parse_jma_coord(raw: &str, is_lat: bool) -> Option<f64> {
    let upper = raw.trim().to_ascii_uppercase();
    let sign = if upper.contains('S') || upper.contains('W') {
        -1.0
    } else {
        1.0
    };
    // DMS format like `35°41'20"` or `35 41 20.5`
    if upper.contains('°') || upper.contains('\'') || upper.contains('度') {
        let nums: Vec<f64> = raw
            .split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
            .filter(|t| !t.is_empty())
            .filter_map(|t| t.parse::<f64>().ok())
            .collect();
        if nums.len() >= 2 {
            let deg = nums[0].abs();
            let min = nums[1].abs();
            let sec = nums.get(2).copied().unwrap_or(0.0).abs();
            let val =
                sign * (deg + min / 60.0 + sec / 3600.0) * if nums[0] < 0.0 { -1.0 } else { 1.0 };
            let limit = if is_lat { 90.0 } else { 180.0 };
            return (val.is_finite() && val.abs() <= limit).then_some(val);
        }
    }
    let val = first_number(raw)? * sign;
    let limit = if is_lat { 90.0 } else { 180.0 };
    (val.is_finite() && val.abs() <= limit).then_some(val)
}

fn parse_jma_sampling_rate(raw: &str) -> Option<f64> {
    let lower = raw.to_ascii_lowercase();
    let num = first_number(&lower)?;
    if !(num.is_finite() && num > 0.0) {
        return None;
    }
    if lower.contains("ms") && !lower.contains("hz") {
        // Sample interval in milliseconds (e.g. `10ms` -> 100 Hz)
        Some(1000.0 / num)
    } else if (lower.contains("sec") || lower.ends_with('s')) && !lower.contains("hz") && num < 1.0
    {
        // Sample interval in seconds (e.g. `0.01s` -> 100 Hz)
        Some(1.0 / num)
    } else {
        Some(num)
    }
}

/// Parses JMA timestamps in JST (`UTC+9`, or UTC if explicitly suffixed with `UTC`/`Z`):
/// - `2021 02 13 23 08 00` / `2021 02 13 23 08 00.50`
/// - `95 01 17 05 46 30` (2-digit year from 1990s JMA archives)
/// - `2021/02/13 23:08:00` / `2021-02-13 23:08:00.00`
/// - `2021,02,13,23,08,00` / `2021年02月13日 23時08分00秒`
fn parse_jma_timestamp(raw: &str) -> Option<Epoch> {
    let upper = raw.trim().to_ascii_uppercase();
    let is_utc = upper.contains("UTC") || upper.contains("GMT") || upper.ends_with('Z');
    let tokens: Vec<&str> = raw
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.len() < 6 {
        return None;
    }
    let y_raw: i32 = tokens[0].parse().ok()?;
    let year = if y_raw < 100 {
        if y_raw >= 70 {
            1900 + y_raw
        } else {
            2000 + y_raw
        }
    } else {
        y_raw
    };
    let month: u32 = tokens[1].parse().ok()?;
    let day: u32 = tokens[2].parse().ok()?;
    let hour: u32 = tokens[3].parse().ok()?;
    let minute: u32 = tokens[4].parse().ok()?;
    let sec_f: f64 = tokens[5].parse().ok()?;
    if !sec_f.is_finite() || !(0.0..61.0).contains(&sec_f) {
        return None;
    }
    let sec_whole = (sec_f.floor() as u32).min(59);
    let mut frac_s = sec_f - sec_whole as f64;
    // Older JMA local-gov CSVs (e.g. 2004 Niigata `2004 10 23 17 55 50 00`) include
    // a 7th integer token for centiseconds (2 digits) or milliseconds (3 digits).
    if frac_s == 0.0
        && !tokens[5].contains('.')
        && let Some(sub) = tokens.get(6)
        && !sub.is_empty()
        && sub.len() <= 6
        && sub.bytes().all(|b| b.is_ascii_digit())
        && let Ok(sub_val) = sub.parse::<f64>()
    {
        let scale = 10f64.powi(sub.len() as i32);
        let sub_s = sub_val / scale;
        if (0.0..1.0).contains(&sub_s) {
            frac_s = sub_s;
        }
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time = NaiveTime::from_hms_opt(hour, minute, sec_whole)?;
    let ndt = NaiveDateTime::new(date, time);
    let base_utc = Utc.from_utc_datetime(&ndt).timestamp() as f64 + frac_s;
    Some(if is_utc {
        base_utc
    } else {
        base_utc - JST_OFFSET_S
    })
}

/// Parses the JMA `SITE CODE=` value into `(site_code, site_name)`.
///
/// Real JMA CSVs append comma-separated earthquake metadata after the station
/// name (epicenter lat/lon, depth, Mj, Excel serial date, travel times) — those
/// are NOT station coordinates, so they are ignored here (`LAT.` / `LON.` lines
/// carry the actual station coordinates).
fn parse_jma_site_field(raw: &str) -> (Option<String>, Option<String>) {
    let first = raw
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .trim();
    // Split ASCII alphanumeric code prefix (e.g. `54032 登米市登米町`, `93025能登町宇出津`, `9CF神戸海洋気象台`).
    let code_end = first
        .char_indices()
        .find(|&(_, c)| !c.is_ascii_alphanumeric())
        .map_or(first.len(), |(i, _)| i);
    let code = first[..code_end].trim();
    let name = first[code_end..].trim();
    let site_code = (!code.is_empty()).then(|| code.to_ascii_uppercase());
    let site_name = (!name.is_empty()).then(|| name.to_string());
    (site_code, site_name)
}

/// Extracts the JMA station code from standard JMA CSV filenames when the header
/// `SITE CODE=` line only carries the Japanese station name (e.g. JMA LPGM
/// `acc.zip` files like `4021820240101161100_acc.csv` -> `40218`, or
/// `acc20240808000195028.csv` -> `95028`, or `EA231755_65042.csv` -> `65042`).
fn infer_jma_station_code_from_path(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?.trim();
    let lower = stem.to_ascii_lowercase();
    // Pattern 1: `acc<YYYYMMDD><4-digit seq><5-char station code>` (17+ chars after `acc`)
    if let Some(rest) = lower.strip_prefix("acc")
        && rest.len() >= 17
        && rest[..12].bytes().all(|b| b.is_ascii_digit())
    {
        let code = &stem[stem.len() - 5..];
        if code.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Some(code.to_ascii_uppercase());
        }
    }
    // Pattern 2: `<5-digit code><14-digit YYYYMMDDHHMMSS>_acc` (JMA LPGM acc.zip)
    if let Some(prefix) = lower.strip_suffix("_acc")
        && prefix.len() == 19
        && prefix.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(prefix[..5].to_string());
    }
    // Pattern 3: `<prefix>_<5-digit code>` (e.g. `EA231755_65042`)
    if let Some((_, suffix)) = stem.rsplit_once('_')
        && (3..=5).contains(&suffix.len())
        && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Some(suffix.to_ascii_uppercase());
    }
    None
}

/// How many leading lines [`looks_like_jma_csv`] reads.
const JMA_HEADER_LINES: usize = 28;

fn looks_like_jma_csv(lines: &[String]) -> bool {
    let mut has_site = false;
    let mut has_jma_key = false;
    let mut has_comp = false;
    for line in lines.iter().take(JMA_HEADER_LINES) {
        if line.is_empty() {
            continue;
        }
        let is_hash_comment = line.starts_with('#') || line.starts_with('%');
        let clean = line.trim_start_matches(['#', '%']).trim();
        let has_eq = clean.contains('=');
        if let Some((k, _)) = split_kv(clean) {
            let kn = k.to_ascii_uppercase().replace([' ', '.', '_', '-'], "");
            // Explicit SEED `Network:` headers belong to CWA/GDMS/ObsPy structured text, not JMA CSV.
            if kn == "NETWORK" || kn == "NET" {
                return false;
            }
            match kn.as_str() {
                "SITECODE" | "観測点コード" | "観測点" if !is_hash_comment || has_eq => {
                    has_site = true;
                }
                "STATIONCODE" if !is_hash_comment && has_eq => {
                    has_site = true;
                }
                "INITIALTIME"
                | "SAMPLINGRATE"
                | "SAMPLINGFREQUENCY"
                | "UNIT"
                | "サンプリング周波数"
                | "開始時刻"
                    if !is_hash_comment || has_eq =>
                {
                    has_jma_key = true;
                }
                "LAT" | "LON" | "LATITUDE" | "LONGITUDE" | "緯度" | "経度"
                    if !is_hash_comment && has_eq =>
                {
                    has_jma_key = true;
                }
                _ => {}
            }
        } else if parse_jma_component_header(clean).is_some() {
            has_comp = true;
        }
    }
    has_site && (has_jma_key || has_comp)
}

fn try_read_jma_csv(path: &Path, text: &str) -> Option<LoadedWaveforms> {
    // Normalise the header lines the test reads first, and the rest only
    // for a JMA file.
    let mut raw = text.lines();
    let mut lines: Vec<String> = raw
        .by_ref()
        .take(JMA_HEADER_LINES)
        .map(normalize_jma_line)
        .collect();
    if !looks_like_jma_csv(&lines) {
        return None;
    }
    lines.extend(raw.map(normalize_jma_line));

    let fallback = infer_nslc_from_path(path);
    let mut site_code: Option<String> = None;
    let mut site_name: Option<String> = None;
    let mut lat: Option<f64> = None;
    let mut lon: Option<f64> = None;
    let mut elev_m: f64 = 0.0;
    let mut sample_rate: Option<f64> = None;
    let mut unit_to_gal: f64 = 1.0;
    let mut start_epoch: Option<Epoch> = None;
    let mut origin_epoch: Option<Epoch> = None;
    let mut col_map: Option<Vec<JmaCol>> = None;

    let mut data_start_idx = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let clean = line.trim_start_matches(['#', '%']).trim();
        if let Some(cols) = parse_jma_component_header(clean) {
            col_map = Some(cols);
            data_start_idx = idx + 1;
            break;
        }
        if let Some((k, v)) = split_kv(clean) {
            let kn = k.to_ascii_uppercase().replace([' ', '.', '_', '-'], "");
            let val = v.trim();
            match kn.as_str() {
                "SITECODE" | "STATIONCODE" | "SITE" | "OBSERVATIONSITE" | "観測点コード" => {
                    let (c, n) = parse_jma_site_field(val);
                    if c.is_some() {
                        site_code = c;
                    }
                    if n.is_some() {
                        site_name = n;
                    }
                }
                "SITENAME" | "STATIONNAME" | "観測点名" | "観測点" => {
                    if !val.is_empty() {
                        site_name = Some(val.to_string());
                    }
                }
                "LAT" | "LATITUDE" | "STATIONLAT" | "緯度" => {
                    if let Some(v) = parse_jma_coord(val, true) {
                        lat = Some(v);
                    }
                }
                "LON" | "LONG" | "LONGITUDE" | "STATIONLON" | "経度" => {
                    if let Some(v) = parse_jma_coord(val, false) {
                        lon = Some(v);
                    }
                }
                "ELEV" | "ELEVATION" | "HEIGHT" | "ALTITUDE" | "標高" => {
                    if let Some(v) = first_number(val) {
                        elev_m = v;
                    }
                }
                "SAMPLINGRATE"
                | "SAMPLINGFREQUENCY"
                | "SAMPLING"
                | "SAMPLERATE"
                | "FREQ"
                | "FREQUENCY"
                | "サンプリング周波数"
                | "サンプリング" => {
                    if let Some(sr) = parse_jma_sampling_rate(val) {
                        sample_rate = Some(sr);
                    }
                }
                "UNIT" | "UNITS" | "単位" => {
                    unit_to_gal = parse_jma_unit_to_gal(val);
                }
                "INITIALTIME" | "STARTTIME" | "RECORDTIME" | "開始時刻" | "初期時刻" => {
                    if let Some(ep) = parse_jma_timestamp(val) {
                        start_epoch = Some(ep);
                    }
                }
                "ORIGINTIME" | "発震時" | "発生時刻" => {
                    if let Some(ep) = parse_jma_timestamp(val) {
                        origin_epoch = Some(ep);
                    }
                }
                _ => {}
            }
            data_start_idx = idx + 1;
            continue;
        }
        // If we hit a pure numeric row before seeing an explicit `NS,EW,UD` line, start data here.
        let toks = split_row(clean);
        if toks.len() >= 3 && toks.iter().all(|t| t.parse::<f64>().is_ok()) {
            col_map = Some(if toks.len() == 4 {
                vec![JmaCol::Time, JmaCol::Ns, JmaCol::Ew, JmaCol::Ud]
            } else {
                vec![JmaCol::Ns, JmaCol::Ew, JmaCol::Ud]
            });
            data_start_idx = idx;
            break;
        }
        data_start_idx = idx + 1;
    }

    let cols = col_map?;
    let mut times: Vec<f64> = Vec::new();
    let mut ns: Vec<f32> = Vec::new();
    let mut ew: Vec<f32> = Vec::new();
    let mut ud: Vec<f32> = Vec::new();

    for line in &lines[data_start_idx..] {
        if line.is_empty() {
            continue;
        }
        let toks = split_row(line);
        if toks.len() < cols.len() {
            continue;
        }
        let mut row_time: Option<f64> = None;
        let mut row_ns: Option<f32> = None;
        let mut row_ew: Option<f32> = None;
        let mut row_ud: Option<f32> = None;
        let mut ok = true;

        for (&col, &tok) in cols.iter().zip(toks.iter()) {
            match col {
                JmaCol::Time => {
                    if let Ok(v) = tok.parse::<f64>() {
                        row_time = Some(v);
                    } else if let Some(ep) = parse_jma_timestamp(tok) {
                        row_time = Some(ep);
                    } else {
                        ok = false;
                        break;
                    }
                }
                JmaCol::Ns | JmaCol::Ew | JmaCol::Ud => {
                    let Ok(v) = tok.parse::<f64>() else {
                        ok = false;
                        break;
                    };
                    if !v.is_finite() {
                        ok = false;
                        break;
                    }
                    let gal = (v * unit_to_gal) as f32;
                    match col {
                        JmaCol::Ns => row_ns = Some(gal),
                        JmaCol::Ew => row_ew = Some(gal),
                        JmaCol::Ud => row_ud = Some(gal),
                        _ => {}
                    }
                }
            }
        }
        if !ok {
            continue;
        }
        if let Some(t) = row_time {
            times.push(t);
        }
        if let Some(v) = row_ns {
            ns.push(v);
        }
        if let Some(v) = row_ew {
            ew.push(v);
        }
        if let Some(v) = row_ud {
            ud.push(v);
        }
    }

    if ns.is_empty() && ew.is_empty() && ud.is_empty() {
        return None;
    }

    // Derive sample rate from time column if header didn't specify one.
    if sample_rate.is_none() && times.len() >= 2 {
        let mut dts: Vec<f64> = times
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|&d| d.is_finite() && d > 0.0)
            .collect();
        if !dts.is_empty() {
            dts.sort_by(f64::total_cmp);
            let med = dts[dts.len() / 2];
            if med > 0.0 {
                sample_rate = Some((1.0 / med).round().max(1.0));
            }
        }
    }
    let rate = sample_rate.unwrap_or(100.0);
    let base_start = start_epoch.or(origin_epoch).unwrap_or(0.0);
    let start = match times.first().copied() {
        Some(t0) if t0 > 1e8 => t0,
        Some(t0) => base_start + t0,
        None => base_start,
    };

    let sta = site_code
        .filter(|s| !s.is_empty())
        .or_else(|| infer_jma_station_code_from_path(path))
        .unwrap_or_else(|| fallback.sta.clone());
    let net = "JP";
    let loc = "";

    let mut traces = Vec::with_capacity(3);
    let mut channels = Vec::with_capacity(3);
    if !ns.is_empty() {
        traces.push(Trace::new(
            Nslc::new(net, &sta, loc, "HNN"),
            start,
            rate,
            ns,
        ));
        channels.push(precalibrated_gal_channel(loc, "HNN", rate, 0.0, 0.0));
    }
    if !ew.is_empty() {
        traces.push(Trace::new(
            Nslc::new(net, &sta, loc, "HNE"),
            start,
            rate,
            ew,
        ));
        channels.push(precalibrated_gal_channel(loc, "HNE", rate, 90.0, 0.0));
    }
    if !ud.is_empty() {
        traces.push(Trace::new(
            Nslc::new(net, &sta, loc, "HNZ"),
            start,
            rate,
            ud,
        ));
        channels.push(precalibrated_gal_channel(loc, "HNZ", rate, 0.0, -90.0));
    }

    // Older JMA archives (e.g. 2001 Geiyo) encode unknown station coordinates as `0.0000, 0.0000`.
    let (st_lat, st_lon) = match (lat, lon) {
        (Some(la), Some(lo)) if la.abs() < 1e-6 && lo.abs() < 1e-6 => (f64::NAN, f64::NAN),
        (Some(la), Some(lo)) => (la, lo),
        _ => (f64::NAN, f64::NAN),
    };
    let mut station = Station::new(net, &sta, st_lat, st_lon, elev_m);
    if let Some(name) = site_name {
        station.name = name;
    }
    station.channels = channels;

    Some(LoadedWaveforms {
        format: "JMA CSV",
        traces,
        stations: vec![station],
    })
}

// ---------------------------------------------------------------------------
// NIED K-NET / KiK-net Official CSV (`#K-NET CSV`)
// ---------------------------------------------------------------------------

fn try_read_nied_csv(path: &Path, text: &str) -> Option<LoadedWaveforms> {
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    let first = lines.first()?.trim();
    if first != "#K-NET CSV" {
        return None;
    }
    let fallback = infer_nslc_from_path(path);
    fn strip_hash(s: &str) -> &str {
        s.trim().trim_start_matches('#').trim()
    }

    let mut sta = fallback.sta;
    let mut lat = f64::NAN;
    let mut lon = f64::NAN;
    let mut elev_m = 0.0;
    let mut rate = 100.0;
    let mut header_cols: Vec<String> = Vec::new();
    let mut data_start = 0usize;

    let mut i = 1usize;
    while i < lines.len() {
        let cur = strip_hash(lines[i]);
        if cur.starts_with("Code,Latitude,Longitude") && i + 1 < lines.len() {
            let vals: Vec<&str> = strip_hash(lines[i + 1]).split(',').map(str::trim).collect();
            if let Some(code) = vals.first().filter(|s| !s.is_empty()) {
                sta = code.to_ascii_uppercase();
            }
            if let Some(v) = vals.get(1).and_then(|s| s.parse::<f64>().ok()) {
                lat = v;
            }
            if let Some(v) = vals.get(2).and_then(|s| s.parse::<f64>().ok()) {
                lon = v;
            }
            if let Some(v) = vals.last().and_then(|s| s.parse::<f64>().ok()) {
                elev_m = v;
            }
            i += 2;
            continue;
        }
        if cur.eq_ignore_ascii_case("SamplingFrequency(Hz)") && i + 1 < lines.len() {
            if let Some(v) = first_number(strip_hash(lines[i + 1]))
                && v > 0.0
            {
                rate = v;
            }
            i += 2;
            continue;
        }
        if cur.starts_with("Time,RelativeTime") {
            header_cols = cur.split(',').map(|s| s.trim().to_string()).collect();
            data_start = i + 1;
            break;
        }
        i += 1;
    }

    if data_start == 0 || header_cols.len() < 5 {
        return None;
    }
    let n_ch = header_cols.len() - 2; // 3 for K-NET, 6 for KiK-net
    if n_ch != 3 && n_ch != 6 {
        return None;
    }

    let mut start: Option<Epoch> = None;
    let mut bufs: Vec<Vec<f32>> = vec![Vec::new(); n_ch];
    for line in &lines[data_start..] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if parts.len() < n_ch + 2 {
            continue;
        }
        if start.is_none() {
            start = parse_jma_timestamp(parts[0]);
        }
        let mut parsed_row = Vec::with_capacity(n_ch);
        let mut ok = true;
        for tok in &parts[2..2 + n_ch] {
            match tok.parse::<f32>() {
                Ok(v) if v.is_finite() => parsed_row.push(v),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            for (buf, v) in bufs.iter_mut().zip(parsed_row) {
                buf.push(v);
            }
        }
    }
    if bufs[0].is_empty() {
        return None;
    }

    let start_ep = start.unwrap_or(0.0);
    let net = "JP";
    let mut traces = Vec::with_capacity(n_ch);
    let mut channels = Vec::with_capacity(n_ch);
    let specs: &[(&str, &str, f64, f64)] = if n_ch == 3 {
        &[
            ("", "HNN", 0.0, 0.0),
            ("", "HNE", 90.0, 0.0),
            ("", "HNZ", 0.0, -90.0),
        ]
    } else {
        // KiK-net: first 3 = borehole ("00"), last 3 = surface ("10")
        &[
            ("00", "HNN", 0.0, 0.0),
            ("00", "HNE", 90.0, 0.0),
            ("00", "HNZ", 0.0, -90.0),
            ("10", "HNN", 0.0, 0.0),
            ("10", "HNE", 90.0, 0.0),
            ("10", "HNZ", 0.0, -90.0),
        ]
    };
    for ((loc, cha, az, dip), data) in specs.iter().zip(bufs) {
        traces.push(Trace::new(
            Nslc::new(net, &sta, loc, cha),
            start_ep,
            rate,
            data,
        ));
        channels.push(precalibrated_gal_channel(loc, cha, rate, *az, *dip));
    }

    let mut station = Station::new(net, &sta, lat, lon, elev_m);
    station.channels = channels;

    Some(LoadedWaveforms {
        format: "NIED CSV",
        traces,
        stations: vec![station],
    })
}

// ---------------------------------------------------------------------------
// CWA / GDMS / TSMIP TXT & Generic CSV / TSV / Numeric ASCII
// ---------------------------------------------------------------------------

fn try_read_structured_text(path: &Path, text: &str) -> Option<LoadedWaveforms> {
    let fallback = infer_nslc_from_path(path);
    let mut net = fallback.net.clone();
    let mut sta = fallback.sta.clone();
    let mut loc = fallback.loc.clone();
    let mut cha = fallback.cha.clone();
    let mut header_start: Option<Epoch> = None;
    let mut header_rate: Option<f64> = None;
    let mut header_lat: Option<f64> = None;
    let mut header_lon: Option<f64> = None;
    let mut header_elev: Option<f64> = None;
    let mut col_names: Vec<String> = Vec::new();

    let mut timestamps: Vec<f64> = Vec::new();
    let mut columns: Vec<Vec<f32>> = Vec::new();
    let mut first_col_is_time: Option<bool> = None;

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Comment / key-value metadata lines (`#`, `%`, or `Key: Value` / `Key = Value`).
        let is_comment = trimmed.starts_with('#') || trimmed.starts_with('%');
        let meta_line = if is_comment {
            trimmed.trim_start_matches(['#', '%']).trim()
        } else {
            trimmed
        };
        if is_comment || looks_like_kv_header(meta_line) {
            if let Some((k, v)) = split_kv(meta_line) {
                let key = k
                    .to_ascii_lowercase()
                    .replace([' ', '_', '-', '(', ')'], "");
                let val = v.trim();
                match key.as_str() {
                    "network" | "net" => {
                        if is_code(val, 1, 2) {
                            net = val.to_ascii_uppercase();
                        }
                    }
                    "station" | "stationcode" | "sta" | "stacode" => {
                        if let Some(tok) = val.split_whitespace().next() {
                            let code = tok.to_ascii_uppercase();
                            if let Some(short) = tsmip_code(&code) {
                                sta = short.into();
                                if net == "XX" {
                                    net = "TW".into();
                                }
                            } else if is_code(tok, 1, 5) {
                                sta = code;
                            }
                        }
                    }
                    "location" | "loc" => {
                        if val.len() <= 2 {
                            loc = val.to_ascii_uppercase();
                        }
                    }
                    "channel" | "cha" | "component" | "comp" => {
                        if let Some(tok) = val.split_whitespace().next()
                            && is_code(tok, 1, 3)
                        {
                            cha = tok.to_ascii_uppercase();
                        }
                    }
                    "starttime" | "origintime" | "start" | "begin" => {
                        if let Some(ep) = parse_timestamp(val) {
                            header_start = Some(ep);
                        }
                    }
                    "samplerate" | "sampleratehz" | "samplingrate" | "samplingratehz" | "rate"
                    | "sps" | "fs" => {
                        if let Some(num) = first_number(val)
                            && num > 0.0
                        {
                            header_rate = Some(num);
                        }
                    }
                    "delta" | "dt" | "sampleinterval" => {
                        if let Some(num) = first_number(val)
                            && num > 0.0
                        {
                            header_rate = Some(1.0 / num);
                        }
                    }
                    "latitude" | "lat" | "stationlat" => {
                        if let Some(num) = first_number(val)
                            && (-90.0..=90.0).contains(&num)
                        {
                            header_lat = Some(num);
                        }
                    }
                    "longitude" | "lon" | "lng" | "stationlon" => {
                        if let Some(num) = first_number(val)
                            && (-180.0..=180.0).contains(&num)
                        {
                            header_lon = Some(num);
                        }
                    }
                    "elevation" | "elev" | "elevationm" | "altitude" => {
                        if let Some(num) = first_number(val) {
                            header_elev = Some(num);
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }

        // Split row by comma/tab/whitespace.
        let tokens = split_row(trimmed);
        if tokens.is_empty() {
            continue;
        }

        // Try parsing as data row: either (ISO-timestamp, f32...) or (f64, f32...) or (f32...).
        if let Some(t_iso) = parse_iso_timestamp(tokens[0]) {
            let vals: Option<Vec<f32>> =
                tokens[1..].iter().map(|s| s.parse::<f32>().ok()).collect();
            if let Some(vals) = vals
                && !vals.is_empty()
            {
                first_col_is_time = Some(true);
                if columns.is_empty() {
                    columns.resize_with(vals.len(), Vec::new);
                }
                if vals.len() == columns.len() {
                    timestamps.push(t_iso);
                    for (col, v) in columns.iter_mut().zip(vals) {
                        col.push(v);
                    }
                }
                continue;
            }
        }

        if let Some(nums) = tokens
            .iter()
            .map(|s| s.parse::<f64>().ok())
            .collect::<Option<Vec<f64>>>()
        {
            if columns.is_empty() {
                // Decide whether col 0 is time:
                // - Header says col 0 is Time/Sec/Timestamp, OR
                // - 2 columns or 4 columns (Time + Z + N + E) where col 0 is monotonic/epoch.
                let header_says_time = col_names.first().is_some_and(|h| {
                    let l = h.to_ascii_lowercase();
                    l.contains("time") || l == "t" || l == "sec" || l == "s" || l == "epoch"
                });
                let looks_time_table = header_says_time || nums.len() == 2 || nums.len() == 4;
                first_col_is_time = Some(looks_time_table && nums.len() >= 2);
                let data_cols = if first_col_is_time == Some(true) {
                    nums.len() - 1
                } else {
                    nums.len()
                };
                columns.resize_with(data_cols, Vec::new);
            }
            if first_col_is_time == Some(true) {
                if nums.len() == columns.len() + 1 {
                    timestamps.push(nums[0]);
                    for (col, &v) in columns.iter_mut().zip(&nums[1..]) {
                        col.push(v as f32);
                    }
                }
            } else if nums.len() == columns.len() {
                for (col, &v) in columns.iter_mut().zip(&nums) {
                    col.push(v as f32);
                }
            }
            continue;
        }

        // Non-numeric row before data begins: treat as column header (`Time, U, N, E`, etc.).
        if columns.is_empty() && tokens.len() <= 16 {
            col_names = tokens.iter().map(|s| (*s).to_string()).collect();
        }
    }

    if columns.is_empty() || columns[0].is_empty() {
        return None;
    }

    // Verify if monotonic timestamps actually look like a time axis; if not, treat col 0 as data.
    if first_col_is_time == Some(true) && timestamps.len() >= 2 {
        let mut dts: Vec<f64> = timestamps
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|&d| d.is_finite() && d > 0.0)
            .collect();
        if dts.len() * 2 < timestamps.len().saturating_sub(1) {
            // Column 0 is NOT monotonically increasing -> put it back as data column 0.
            let c0: Vec<f32> = timestamps.iter().map(|&v| v as f32).collect();
            columns.insert(0, c0);
            timestamps.clear();
            first_col_is_time = Some(false);
        } else if header_rate.is_none() {
            dts.sort_by(f64::total_cmp);
            let med_dt = dts[dts.len() / 2];
            if med_dt > 0.0 {
                header_rate = Some(1.0 / med_dt);
            }
        }
    }

    let rate = header_rate.unwrap_or(100.0);
    let start = if let Some(t0) = timestamps.first().copied() {
        if t0 > 1e8 {
            // Absolute Unix epoch seconds.
            t0
        } else {
            // Relative seconds offset from header start time.
            header_start.unwrap_or(0.0) + t0
        }
    } else {
        header_start.unwrap_or(0.0)
    };

    let data_headers: Vec<&str> = if first_col_is_time == Some(true) && col_names.len() > 1 {
        col_names[1..].iter().map(String::as_str).collect()
    } else {
        col_names.iter().map(String::as_str).collect()
    };

    let mut traces = Vec::with_capacity(columns.len());
    for (idx, data) in columns.into_iter().enumerate() {
        let col_nslc =
            resolve_column_nslc(&net, &sta, &loc, &cha, idx, data_headers.get(idx).copied());
        traces.push(Trace::new(col_nslc, start, rate, data));
    }

    let mut stations = Vec::new();
    if let (Some(lat), Some(lon)) = (header_lat, header_lon) {
        stations.push(Station::new(
            &net,
            &sta,
            lat,
            lon,
            header_elev.unwrap_or(0.0),
        ));
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = match ext.as_str() {
        "csv" => "CSV",
        "tsv" => "TSV",
        _ => "TXT",
    };

    Some(LoadedWaveforms {
        format,
        traces,
        stations,
    })
}

fn resolve_column_nslc(
    net: &str,
    sta: &str,
    loc: &str,
    default_cha: &str,
    idx: usize,
    col_header: Option<&str>,
) -> Nslc {
    if let Some(h) = col_header {
        let h = h.trim();
        // Full NSLC column name like `TW.NACB..BHZ`
        if let Some(parsed) = Nslc::parse(h) {
            return parsed;
        }
        let upper = h.to_ascii_uppercase();
        if is_code(&upper, 3, 3) && upper != "VAL" && upper != "AMP" {
            return Nslc::new(net, sta, loc, &upper);
        }
        // Component short names common in CWA / TSMIP / CSV files: Z/U/V/UD, N/NS, E/EW
        let comp = match upper.as_str() {
            "Z" | "U" | "V" | "UD" | "UP" | "VERT" | "VERTICAL" | "HNZ" | "HLZ" | "BHZ" | "HHZ" => {
                Some('Z')
            }
            "N" | "NS" | "NORTH" | "HNN" | "HLN" | "BHN" | "HHN" => Some('N'),
            "E" | "EW" | "EAST" | "HNE" | "HLE" | "BHE" | "HHE" => Some('E'),
            _ => None,
        };
        if let Some(c) = comp {
            return Nslc::new(net, sta, loc, &replace_component(default_cha, c));
        }
    }
    let cha = match idx {
        0 => default_cha.to_string(),
        1 => replace_component(default_cha, 'N'),
        2 => replace_component(default_cha, 'E'),
        _ => format!("CH{}", idx + 1),
    };
    Nslc::new(net, sta, loc, &cha)
}

fn looks_like_kv_header(line: &str) -> bool {
    let Some((k, _)) = split_kv(line) else {
        return false;
    };
    let k = k.trim();
    !k.is_empty()
        && k.len() <= 32
        && k.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && !k.contains(',')
        && k.parse::<f64>().is_err()
        && parse_iso_timestamp(line.split_whitespace().next().unwrap_or("")).is_none()
}

fn split_kv(line: &str) -> Option<(&str, &str)> {
    let colon = line.find(':');
    let eq = line.find('=');
    let pos = match (colon, eq) {
        (Some(c), Some(e)) => c.min(e),
        (Some(c), None) => c,
        (None, Some(e)) => e,
        (None, None) => return None,
    };
    Some((&line[..pos], &line[pos + 1..]))
}

fn split_row(line: &str) -> Vec<&str> {
    if line.contains(',') {
        line.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else if line.contains('\t') {
        line.split('\t')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        line.split_whitespace().collect()
    }
}

fn first_number(s: &str) -> Option<f64> {
    s.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .find(|tok| !tok.is_empty())
        .and_then(|tok| tok.parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn parse_timestamp(s: &str) -> Option<Epoch> {
    if let Some(ep) = parse_iso_timestamp(s) {
        return Some(ep);
    }
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 1e8)
}

fn parse_iso_timestamp(s: &str) -> Option<Epoch> {
    let s = s.trim();
    if s.len() < 10 || !s.as_bytes()[0..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_nanos_opt()? as f64 / 1e9);
    }
    let normalized = s.replace('/', "-").replace(' ', "T");
    let trimmed = normalized.trim_end_matches('Z');
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%jT%H:%M:%S%.f",
        "%Y-%jT%H:%M:%S",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            let dt = Utc.from_utc_datetime(&ndt);
            return Some(dt.timestamp_nanos_opt()? as f64 / 1e9);
        }
    }
    // Date only -> midnight UTC
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let ndt = d.and_time(NaiveTime::MIN);
        return Some(Utc.from_utc_datetime(&ndt).timestamp() as f64);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_sac_binary(le: bool, nslc: &Nslc, rate: f64, samples: &[f32]) -> Vec<u8> {
        let mut buf = vec![0u8; SAC_HEADER_BYTES + samples.len() * 4];
        let write_f = |buf: &mut [u8], word: usize, v: f32| {
            let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
            buf[word * 4..word * 4 + 4].copy_from_slice(&b);
        };
        let write_i = |buf: &mut [u8], word: usize, v: i32| {
            let off = (70 + word) * 4;
            let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
            buf[off..off + 4].copy_from_slice(&b);
        };
        for w in 0..70 {
            write_f(&mut buf, w, SAC_UNDEF_F);
        }
        for w in 0..40 {
            write_i(&mut buf, w, SAC_UNDEF_I);
        }
        buf[440..632].fill(b' ');
        write_f(&mut buf, 0, (1.0 / rate) as f32); // DELTA
        write_f(&mut buf, 5, 0.5); // B
        write_f(&mut buf, 31, 24.17); // STLA
        write_f(&mut buf, 32, 121.59); // STLO
        write_f(&mut buf, 33, 150.0); // STEL
        write_i(&mut buf, 0, 2026); // NZYEAR
        write_i(&mut buf, 1, 1); // NZJDAY
        write_i(&mut buf, 2, 12); // NZHOUR
        write_i(&mut buf, 3, 0); // NZMIN
        write_i(&mut buf, 4, 0); // NZSEC
        write_i(&mut buf, 5, 0); // NZMSEC
        write_i(&mut buf, 6, 6); // NVHDR = 6
        write_i(&mut buf, 9, samples.len() as i32); // NPTS
        let write_s = |buf: &mut [u8], off: usize, s: &str| {
            let b = s.as_bytes();
            buf[off..off + b.len().min(8)].copy_from_slice(&b[..b.len().min(8)]);
        };
        write_s(&mut buf, 440, &nslc.sta);
        write_s(&mut buf, 464, &nslc.loc);
        write_s(&mut buf, 600, &nslc.cha);
        write_s(&mut buf, 608, &nslc.net);
        for (i, &v) in samples.iter().enumerate() {
            let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
            let off = SAC_HEADER_BYTES + i * 4;
            buf[off..off + 4].copy_from_slice(&b);
        }
        buf
    }

    #[test]
    fn reads_miniseed_via_dispatcher() {
        let trace = Trace::new(
            Nslc::new("TW", "NACB", "", "BHZ"),
            1_700_000_000.0,
            20.0,
            vec![1.0, 2.0, -3.0, 4.0],
        );
        let bytes = qn_mseed::write_traces(
            std::slice::from_ref(&trace),
            qn_mseed::Encoding::Steim2,
            512,
        )
        .expect("encode mseed");
        let loaded = read_waveform_file(Path::new("sample.mseed"), &bytes).expect("decode mseed");
        assert_eq!(loaded.format, "MiniSEED");
        assert_eq!(loaded.traces, vec![trace]);
    }

    #[test]
    fn reads_sac_binary_little_and_big_endian_with_station_coords() {
        let nslc = Nslc::new("TW", "NACB", "00", "BHZ");
        let samples = vec![0.25, -0.5, 1.0, 2.5];
        for le in [true, false] {
            let bytes = build_sac_binary(le, &nslc, 100.0, &samples);
            let loaded = read_waveform_file(Path::new("test.sac"), &bytes).expect("decode sac");
            assert_eq!(loaded.format, "SAC");
            assert_eq!(loaded.traces.len(), 1);
            assert_eq!(loaded.traces[0].nslc, nslc);
            assert!((loaded.traces[0].rate - 100.0).abs() < 1e-3);
            assert_eq!(loaded.traces[0].data, samples);
            assert_eq!(loaded.stations.len(), 1);
            assert!((loaded.stations[0].lat - 24.17).abs() < 1e-2);
            assert!((loaded.stations[0].lon - 121.59).abs() < 1e-2);
        }
    }

    #[test]
    fn reads_sac_alpha() {
        let mut s = String::new();
        // 14 float lines (DELTA = 0.05 -> 20 Hz, B = 0.0)
        for line in 0..14 {
            for col in 0..5 {
                let w = line * 5 + col;
                let v = match w {
                    0 => 0.05,
                    5 => 0.0,
                    _ => -12345.0,
                };
                s.push_str(&format!("{v:15.7}"));
            }
            s.push('\n');
        }
        // 8 int lines (year 2026, jday 1, nvhdr 6, npts 4)
        for line in 0..8 {
            for col in 0..5 {
                let w = line * 5 + col;
                let v = match w {
                    0 => 2026,
                    1 => 1,
                    2..=5 => 0,
                    6 => 6,
                    9 => 4,
                    _ => -12345,
                };
                s.push_str(&format!("{v:10}"));
            }
            s.push('\n');
        }
        // 8 string lines
        s.push_str("YULB    -12345          \n");
        for _ in 0..6 {
            s.push_str("-12345  -12345  -12345  \n");
        }
        s.push_str("BHZ     TW      -12345  \n");
        s.push_str("1.0 2.0 3.0 4.0\n");

        let loaded = read_waveform_file(Path::new("yulb.saca"), s.as_bytes()).expect("sac alpha");
        assert_eq!(loaded.format, "SAC Alpha");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("TW", "YULB", "", "BHZ"));
        assert!((loaded.traces[0].rate - 20.0).abs() < 1e-3);
        assert_eq!(loaded.traces[0].data, vec![1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn reads_segy_and_su() {
        // SEG-Y with 1 IEEE float trace (format 5)
        let mut segy = vec![0u8; 3600 + 240 + 4 * 4];
        segy[3200 + 16..3200 + 18].copy_from_slice(&10_000u16.to_be_bytes()); // dt = 10ms -> 100 Hz
        segy[3200 + 20..3200 + 22].copy_from_slice(&4u16.to_be_bytes()); // ns = 4
        segy[3200 + 24..3200 + 26].copy_from_slice(&5u16.to_be_bytes()); // format = IEEE f32
        segy[3600 + 114..3600 + 116].copy_from_slice(&4u16.to_be_bytes());
        segy[3600 + 116..3600 + 118].copy_from_slice(&10_000u16.to_be_bytes());
        for (i, v) in [1.5f32, -2.5, 3.5, -4.5].into_iter().enumerate() {
            let off = 3600 + 240 + i * 4;
            segy[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }
        let loaded = read_waveform_file(Path::new("TW.SSLB..HHZ.sgy"), &segy).expect("segy");
        assert_eq!(loaded.format, "SEG-Y");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("TW", "SSLB", "", "HHZ"));
        assert!((loaded.traces[0].rate - 100.0).abs() < 1e-6);
        assert_eq!(loaded.traces[0].data, vec![1.5, -2.5, 3.5, -4.5]);

        // SU (little-endian 240-byte trace header + IEEE f32)
        let mut su = vec![0u8; 240 + 3 * 4];
        su[114..116].copy_from_slice(&3u16.to_le_bytes());
        su[116..118].copy_from_slice(&20_000u16.to_le_bytes()); // 50 Hz
        for (i, v) in [10.0f32, 20.0, 30.0].into_iter().enumerate() {
            let off = 240 + i * 4;
            su[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        let loaded = read_waveform_file(Path::new("line1.su"), &su).expect("su");
        assert_eq!(loaded.format, "SU");
        assert!((loaded.traces[0].rate - 50.0).abs() < 1e-6);
        assert_eq!(loaded.traces[0].data, vec![10.0, 20.0, 30.0]);
    }

    /// SEG-Y takes a trace's sample count and interval from the binary
    /// header when its own are zero, and stops at a trace that runs past
    /// the end; SU needs every byte to belong to a trace, in either byte order.
    #[test]
    fn segy_and_su_walk_their_trace_headers() {
        fn push_trace(buf: &mut Vec<u8>, ns: u16, dt_us: u16, year: i16, samples: &[i16]) {
            let mut hdr = [0u8; 240];
            hdr[114..116].copy_from_slice(&ns.to_be_bytes());
            hdr[116..118].copy_from_slice(&dt_us.to_be_bytes());
            hdr[156..158].copy_from_slice(&year.to_be_bytes());
            hdr[158..160].copy_from_slice(&1i16.to_be_bytes());
            buf.extend_from_slice(&hdr);
            for s in samples {
                buf.extend_from_slice(&s.to_be_bytes());
            }
        }
        // Big-endian int16 (format 3), 3 samples at 200 Hz in the binary header.
        let mut segy = vec![0u8; 3600];
        segy[3200 + 16..3200 + 18].copy_from_slice(&5_000u16.to_be_bytes());
        segy[3200 + 20..3200 + 22].copy_from_slice(&3u16.to_be_bytes());
        segy[3200 + 24..3200 + 26].copy_from_slice(&3u16.to_be_bytes());
        push_trace(&mut segy, 0, 0, 26, &[1, -2, 3]);
        push_trace(&mut segy, 2, 10_000, 2025, &[7, 8]);
        push_trace(&mut segy, 5, 10_000, 2025, &[9]);
        let loaded = read_waveform_file(Path::new("TW.SSLB..HHZ.sgy"), &segy).expect("segy");
        assert_eq!(loaded.format, "SEG-Y");
        assert_eq!(
            loaded.traces.len(),
            2,
            "the truncated third trace ends the walk"
        );
        let t = &loaded.traces;
        assert_eq!(t[0].nslc, Nslc::new("TW", "SSLB", "", "HHZ"));
        assert_eq!(t[1].nslc, Nslc::new("TW", "SSLB", "", "HHN"));
        assert_eq!(t[0].data, [1.0, -2.0, 3.0]);
        assert_eq!(t[1].data, [7.0, 8.0]);
        assert_eq!((t[0].rate, t[1].rate), (200.0, 100.0));
        let jan1 = |y: i32| Utc.with_ymd_and_hms(y, 1, 1, 0, 0, 0).unwrap().timestamp() as f64;
        assert_eq!((t[0].start, t[1].start), (jan1(2026), jan1(2025)));
        segy.truncate(3600 + 240 + 6 + 240 + 4);
        segy[3200 + 24..3200 + 26].copy_from_slice(&4u16.to_be_bytes());
        let err = read_waveform_file(Path::new("x.sgy"), &segy).unwrap_err();
        assert_eq!(err, "invalid SEG-Y binary header");

        let mut su = Vec::new();
        for samples in [[1.0f32, 2.0], [3.0, 4.0]] {
            let mut hdr = [0u8; 240];
            hdr[114..116].copy_from_slice(&2u16.to_be_bytes());
            hdr[116..118].copy_from_slice(&4_000u16.to_be_bytes());
            su.extend_from_slice(&hdr);
            for s in samples {
                su.extend_from_slice(&s.to_be_bytes());
            }
        }
        let loaded = read_waveform_file(Path::new("TW.SSLB..HHZ.su"), &su).expect("big-endian su");
        assert_eq!(loaded.format, "SU");
        assert_eq!(loaded.traces.len(), 2);
        assert_eq!(loaded.traces[1].nslc, Nslc::new("TW", "SSLB", "", "HHN"));
        assert_eq!(loaded.traces[1].data, [3.0, 4.0]);
        assert_eq!(loaded.traces[0].rate, 250.0);
        su.extend_from_slice(&[0u8; 7]);
        let err = read_waveform_file(Path::new("line2.su"), &su).unwrap_err();
        assert_eq!(err, "invalid Seismic Unix (SU) trace headers");
    }

    #[test]
    fn sac_alpha_and_binary_keep_the_station_coordinates() {
        let alpha = |stla: f64, stlo: f64, stel: f64| {
            let mut s = String::new();
            for line in 0..14 {
                for col in 0..5 {
                    let v = match line * 5 + col {
                        0 => 0.05,
                        5 => 0.0,
                        31 => stla,
                        32 => stlo,
                        33 => stel,
                        _ => -12345.0,
                    };
                    s.push_str(&format!("{v:15.7}"));
                }
                s.push('\n');
            }
            for line in 0..8 {
                for col in 0..5 {
                    let v = match line * 5 + col {
                        0 => 2026,
                        1 => 1,
                        2..=5 => 0,
                        6 => 6,
                        9 => 2,
                        _ => -12345,
                    };
                    s.push_str(&format!("{v:10}"));
                }
                s.push('\n');
            }
            s.push_str("YULB    -12345          \n");
            for _ in 0..6 {
                s.push_str("-12345  -12345  -12345  \n");
            }
            s.push_str("BHZ     TW      -12345  \n1.0 2.0\n");
            s
        };
        let read = |text: String| read_waveform_file(Path::new("yulb.saca"), text.as_bytes());
        let with = read(alpha(23.5, 121.25, -12345.0)).expect("sac alpha");
        assert_eq!(with.stations.len(), 1);
        let st = &with.stations[0];
        assert_eq!(st.id, qn_core::StationId::new("TW", "YULB"));
        assert_eq!((st.lat, st.lon, st.elev_m), (23.5, 121.25, 0.0));
        let high = read(alpha(23.5, 121.25, 812.5)).expect("sac alpha");
        assert_eq!(high.stations[0].elev_m, 812.5);
        assert!(read(alpha(95.0, 121.25, 0.0)).unwrap().stations.is_empty());
        assert!(
            read(alpha(23.5, -12345.0, 0.0))
                .unwrap()
                .stations
                .is_empty()
        );

        let nslc = Nslc::new("TW", "NACB", "00", "BHZ");
        let bytes = build_sac_binary(true, &nslc, 100.0, &[1.0, 2.0]);
        let st = &read_waveform_file(Path::new("t.sac"), &bytes)
            .unwrap()
            .stations[0];
        assert_eq!(st.id, qn_core::StationId::new("TW", "NACB"));
        assert_eq!(
            (st.lat, st.lon, st.elev_m),
            (f64::from(24.17f32), f64::from(121.59f32), 150.0)
        );
    }

    #[test]
    fn decodes_text_in_every_supported_encoding() {
        let decoded = |bytes: &[u8]| decode_text_bytes(bytes).map(|t| t.to_string());
        assert_eq!(decoded(b"\xEF\xBB\xBFabc"), Some("abc".into()));
        assert_eq!(
            decoded(b"\xEF\xBB\xBF\xFF"),
            None,
            "a BOM before invalid UTF-8"
        );
        let utf16 = |be: bool| {
            let mut out = if be {
                vec![0xFE, 0xFF]
            } else {
                vec![0xFF, 0xFE]
            };
            for unit in "hi 地震".encode_utf16() {
                out.extend(if be {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                });
            }
            out
        };
        assert_eq!(decoded(&utf16(false)), Some("hi 地震".into()));
        assert_eq!(decoded(&utf16(true)), Some("hi 地震".into()));
        assert_eq!(decoded("héllo 地震".as_bytes()), Some("héllo 地震".into()));
        assert_eq!(decoded(b"ab\0cd"), None, "binary");
        assert_eq!(decoded(b""), None);
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("登米市,38.65");
        assert_eq!(decoded(&sjis), Some("登米市,38.65".into()));
    }

    /// The JMA test reads only the first 28 lines, but every line is
    /// normalised (full-width digits, ideographic spaces, trailing commas).
    #[test]
    fn reads_a_long_jma_csv_with_full_width_rows_past_the_header() {
        let mut doc = String::from(
            "SITE CODE= 54032 登米市登米町\n LAT.=   38.6580\n LON.=  141.2761\n \
             SAMPLING RATE= 100Hz\n UNIT  = gal(cm/s/s)\nINITIAL TIME = 2021 02 13 23 08 00\n\
             NS,EW,UD\n",
        );
        for k in 0..40 {
            let row = format!("{k}.5,-{k}.25,{k}.0");
            if k < 20 {
                doc.push_str(&row);
            } else {
                doc.push('\u{3000}');
                doc.extend(row.chars().map(|c| match c {
                    '0'..='9' | '.' | ',' | '-' => char::from_u32(c as u32 + 0xFEE0).unwrap(),
                    _ => c,
                }));
                doc.push_str(",,,");
            }
            doc.push('\n');
        }
        let loaded = read_waveform_file(Path::new("long.csv"), doc.as_bytes()).expect("jma csv");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces.len(), 3);
        let want: Vec<f32> = (0..40).map(|k| k as f32 + 0.5).collect();
        assert_eq!(loaded.traces[0].data, want);
        assert_eq!(loaded.traces[1].data[39], -39.25);
        assert_eq!(loaded.traces[2].data[25], 25.0);
    }

    /// A file that only looks like MiniSEED is decoded once and falls
    /// through the other readers.
    #[test]
    fn a_broken_miniseed_reports_by_extension() {
        let mut bytes = vec![0u8; 48];
        bytes[..8].copy_from_slice(b"000001D ");
        assert_eq!(
            read_waveform_file(Path::new("a.mseed"), &bytes).unwrap_err(),
            "MiniSEED decode failed or no waveform records"
        );
        assert_eq!(
            read_waveform_file(Path::new("a.mseed3"), &bytes).unwrap_err(),
            "unsupported or unrecognized waveform format (.mseed3)"
        );
        assert_eq!(
            read_waveform_file(Path::new("a.dat"), &bytes).unwrap_err(),
            "unsupported or unrecognized waveform format (.dat)"
        );
    }

    #[test]
    fn reads_obspy_slist_and_tspair() {
        let ascii = "\
TIMESERIES TW_NACB_00_BHZ_M, 4 samples, 20 sps, 2026-12-13T08:00:00.000000, SLIST, FLOAT, COUNTS
1.0 2.0
3.0 4.0
TIMESERIES TW_NACB_00_BHN_M, 2 samples, 20 sps, 2026-12-13T08:00:00.000000, TSPAIR, FLOAT, COUNTS
2026-12-13T08:00:00.000000  -5.0
2026-12-13T08:00:00.050000  6.0
";
        let loaded = read_waveform_file(Path::new("iris.ascii"), ascii.as_bytes()).expect("ascii");
        assert_eq!(loaded.format, "ASCII");
        assert_eq!(loaded.traces.len(), 2);
        assert_eq!(loaded.traces[0].nslc, Nslc::new("TW", "NACB", "00", "BHZ"));
        assert_eq!(loaded.traces[0].data, vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(loaded.traces[1].nslc, Nslc::new("TW", "NACB", "00", "BHN"));
        assert_eq!(loaded.traces[1].data, vec![-5.0, 6.0]);
    }

    #[test]
    fn reads_cwa_3c_txt_and_csv() {
        let txt = "\
# Network: TW
# StationCode: TPUB
# StartTime: 2026-12-13T01:02:03Z
# SampleRate(Hz): 100
# Latitude: 23.30
# Longitude: 120.63
Time  U  N  E
0.00  1.0  2.0  3.0
0.01  4.0  5.0  6.0
0.02  7.0  8.0  9.0
";
        let loaded = read_waveform_file(Path::new("tpub.txt"), txt.as_bytes()).expect("cwa txt");
        assert_eq!(loaded.format, "TXT");
        assert_eq!(loaded.traces.len(), 3);
        assert_eq!(loaded.traces[0].nslc, Nslc::new("TW", "TPUB", "", "BHZ"));
        assert_eq!(loaded.traces[1].nslc, Nslc::new("TW", "TPUB", "", "BHN"));
        assert_eq!(loaded.traces[2].nslc, Nslc::new("TW", "TPUB", "", "BHE"));
        assert_eq!(loaded.traces[0].data, vec![1.0, 4.0, 7.0]);
        assert_eq!(loaded.stations.len(), 1);
        assert!((loaded.stations[0].lat - 23.30).abs() < 1e-6);

        // A TSMIP station's older code, in the header or the file name, is
        // the station its miniSEED and RESP files name.
        let tsmip = "\
# StationCode: TAP002
# StartTime: 2026-12-13T01:02:03Z
# SampleRate(Hz): 100
Time  U  N  E
0.00  1.0  2.0  3.0
0.01  4.0  5.0  6.0
";
        let bare = tsmip.replace("# StationCode: TAP002\n", "");
        for (file, text) in [("a.txt", tsmip), ("tap002.txt", bare.as_str())] {
            let loaded = read_waveform_file(Path::new(file), text.as_bytes()).expect(file);
            let ids: Vec<String> = loaded
                .traces
                .iter()
                .map(|t| t.nslc.station_id().to_string())
                .collect();
            assert_eq!(ids, ["TW.A002"; 3], "{file}");
        }

        let csv = "\
timestamp,TW.KMNB..BHZ
2026-12-13T00:00:00.000Z,10.5
2026-12-13T00:00:00.050Z,-20.5
2026-12-13T00:00:00.100Z,30.5
";
        let loaded = read_waveform_file(Path::new("kmnb.csv"), csv.as_bytes()).expect("csv");
        assert_eq!(loaded.format, "CSV");
        assert_eq!(loaded.traces.len(), 1);
        assert_eq!(loaded.traces[0].nslc, Nslc::new("TW", "KMNB", "", "BHZ"));
        assert!((loaded.traces[0].rate - 20.0).abs() < 1e-3);
        assert_eq!(loaded.traces[0].data, vec![10.5, -20.5, 30.5]);
    }

    #[test]
    fn reads_jma_csv_shift_jis_trailing_commas_and_precalibrated_paz() {
        let utf8_doc = "\
SITE CODE= 54032 登米市登米町,38.65,141.27,,,,
 LAT.=   38.6580,,,,,,
 LON.=  141.2761,,,,,,
 SAMPLING RATE= 100Hz,,,,,,
 UNIT  = gal(cm/s/s),,,,,,
INITIAL TIME = 2021 02 13 23 08 00,,,,,,
NS,EW,UD,,,,
0.002,-0.003,0.004,,,,
1.250,-2.500,0.750,,,,
-0.500,0.250,-0.125,,,,
";
        let (sjis_bytes, _, had_err) = encoding_rs::SHIFT_JIS.encode(utf8_doc);
        assert!(!had_err, "fixture encodes cleanly as Shift_JIS");
        // Ensure fixture really is non-UTF-8 Shift_JIS bytes.
        assert!(std::str::from_utf8(&sjis_bytes).is_err());

        let loaded = read_waveform_file(Path::new("acc20210213000154032.csv"), &sjis_bytes)
            .expect("jma csv");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces.len(), 3);
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "54032", "", "HNN"));
        assert_eq!(loaded.traces[1].nslc, Nslc::new("JP", "54032", "", "HNE"));
        assert_eq!(loaded.traces[2].nslc, Nslc::new("JP", "54032", "", "HNZ"));
        assert!((loaded.traces[0].rate - 100.0).abs() < 1e-6);
        // 2021-02-13 23:08:00 JST == 2021-02-13 14:08:00 UTC
        let expected_utc = Utc
            .with_ymd_and_hms(2021, 2, 13, 14, 8, 0)
            .unwrap()
            .timestamp() as f64;
        assert!((loaded.traces[0].start - expected_utc).abs() < 1e-6);
        assert_eq!(loaded.traces[0].data, vec![0.002, 1.25, -0.5]);
        assert_eq!(loaded.traces[1].data, vec![-0.003, -2.5, 0.25]);
        assert_eq!(loaded.traces[2].data, vec![0.004, 0.75, -0.125]);

        assert_eq!(loaded.stations.len(), 1);
        let st = &loaded.stations[0];
        assert_eq!(st.name, "登米市登米町");
        assert!((st.lat - 38.6580).abs() < 1e-6);
        assert!((st.lon - 141.2761).abs() < 1e-6);
        assert_eq!(st.channels.len(), 3);
        assert!(st.channels.iter().all(|c| c.paz.is_some()));
    }

    #[test]
    fn reads_jma_csv_1995_two_digit_year_3char_code_and_reordered_columns() {
        let doc = "\
SITE CODE= 9CF神戸海洋気象台
LAT.= 34.6883
LON.= 135.1800
SAMPLING RATE= 50Hz
UNIT = gal
INITIAL TIME = 95 01 17 05 46 30
EW,UD,NS
10.0,20.0,30.0
40.0,50.0,60.0
";
        let loaded = read_waveform_file(Path::new("kobe95.csv"), doc.as_bytes()).expect("1995 jma");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "9CF", "", "HNN"));
        assert_eq!(loaded.traces[0].data, vec![30.0, 60.0]);
        assert_eq!(loaded.traces[1].nslc, Nslc::new("JP", "9CF", "", "HNE"));
        assert_eq!(loaded.traces[1].data, vec![10.0, 40.0]);
        assert_eq!(loaded.traces[2].nslc, Nslc::new("JP", "9CF", "", "HNZ"));
        assert_eq!(loaded.traces[2].data, vec![20.0, 50.0]);
        assert!((loaded.traces[0].rate - 50.0).abs() < 1e-6);
        // 1995-01-17 05:46:30 JST == 1995-01-16 20:46:30 UTC
        let expected_utc = Utc
            .with_ymd_and_hms(1995, 1, 16, 20, 46, 30)
            .unwrap()
            .timestamp() as f64;
        assert!((loaded.traces[0].start - expected_utc).abs() < 1e-6);
        assert_eq!(loaded.stations[0].name, "神戸海洋気象台");
    }

    #[test]
    fn reads_jma_csv_variant_unit_scaling_time_col_and_extra_headers() {
        let doc = "\
\"SITE CODE＝ 93025 能登町宇出津\"
DATUM= WGS84
LATITUDE= 37.3022
LONGITUDE= 137.1489
ELEV.= 15.0 m
UNIT= m/s^2
START TIME= 2024/01/01 16:10:09.50
MAX. ACC.= 8.12 m/s^2
TIME,N-S,E-W,U-D
0.00,0.10,-0.20,0.05
0.01,0.30,-0.40,0.15
0.02,0.50,-0.60,0.25
";
        let loaded =
            read_waveform_file(Path::new("noto2024.csv"), doc.as_bytes()).expect("noto jma");
        assert_eq!(loaded.format, "JMA CSV");
        // Sample rate inferred from TIME column (dt = 0.01 s -> 100 Hz)
        assert!((loaded.traces[0].rate - 100.0).abs() < 1e-6);
        // Unit m/s^2 converted to gal (* 100)
        assert!((loaded.traces[0].data[0] - 10.0).abs() < 1e-4);
        assert!((loaded.traces[1].data[1] - (-40.0)).abs() < 1e-4);
        assert!((loaded.traces[2].data[2] - 25.0).abs() < 1e-4);
        assert_eq!(loaded.stations[0].name, "能登町宇出津");
    }

    #[test]
    fn reads_nied_knet_and_kiknet_csv() {
        let knet = "\
#K-NET CSV
#Event
#OriginTime,Latitude,Longitude,Depth(km),Magnitude
#2026/07/28 16:27:00,32.70,130.70,10,5.5
#Station
#Code,Latitude,Longitude,Height(m)
#KMM006,32.79,130.74,23
#Record
#SamplingFrequency(Hz)
#100
#DurationTime(s)
#30
#Offset
#NS,EW,UD
#0.0,0.0,0.0
#Time,RelativeTime(s),NS(gal),EW(gal),UD(gal)
2026/07/28 16:27:03.00,0.00,1.5,-2.5,0.5
2026/07/28 16:27:03.01,0.01,3.0,-4.0,1.0
";
        let loaded =
            read_waveform_file(Path::new("KMM006.csv"), knet.as_bytes()).expect("nied knet");
        assert_eq!(loaded.format, "NIED CSV");
        assert_eq!(loaded.traces.len(), 3);
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "KMM006", "", "HNN"));
        assert_eq!(loaded.traces[0].data, vec![1.5, 3.0]);
        assert_eq!(loaded.stations.len(), 1);
        assert!((loaded.stations[0].lat - 32.79).abs() < 1e-6);
        assert!(loaded.stations[0].channels.iter().all(|c| c.paz.is_some()));
    }

    #[test]
    fn reads_jma_website_all_era_variants() {
        // 1. 2024 Hyuganada exact header layout (Shift_JIS, epicenter metadata on line 1)
        let hyuga_utf8 = "\
SITE CODE= 95028日南市南郷町南町        ,31.7382,131.7232, 31.22,7.1,45512.6964767,  8.19, 14.02
 LAT.=   31.5337
 LON.=  131.3717
 SAMPLING RATE= 100Hz
 UNIT  = gal(cm/s/s)
INITIAL TIME = 2024 08 08 16 42 50
 NS,EW,UD
0.011,0.074,0.196
0.039,0.147,0.148
";
        let (hyuga_sjis, _, err) = encoding_rs::SHIFT_JIS.encode(hyuga_utf8);
        assert!(!err);
        let loaded =
            read_waveform_file(Path::new("acc20240808000195028.csv"), &hyuga_sjis).expect("hyuga");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces.len(), 3);
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "95028", "", "HNN"));
        assert_eq!(loaded.stations[0].name, "日南市南郷町南町");
        // Must use station LAT./LON. (31.5337, 131.3717), not epicenter (31.7382, 131.7232).
        assert!((loaded.stations[0].lat - 31.5337).abs() < 1e-6);
        assert!((loaded.stations[0].lon - 131.3717).abs() < 1e-6);

        // 2. JMA LPGM acc.zip variant: `SITE CODE=` has only Japanese name, `LAT=`/`LON=` no dot
        let lpgm = "\
SITE CODE= 河北町吉田
LAT=  38.4455
LON= 140.3143
SAMPLING RATE= 100Hz
UNIT  = gal(cm/s/s)
INITIAL TIME= 2024 01 01 16 11 00
NS, EW, UD
    0.004,    0.049,    0.002
   -0.008,    0.035,   -0.002
";
        let (lpgm_sjis, _, err) = encoding_rs::SHIFT_JIS.encode(lpgm);
        assert!(!err);
        let loaded = read_waveform_file(Path::new("4021820240101161100_acc.csv"), &lpgm_sjis)
            .expect("lpgm acc.zip");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "40218", "", "HNN"));
        assert_eq!(loaded.stations[0].name, "河北町吉田");
        assert!((loaded.stations[0].lat - 38.4455).abs() < 1e-6);

        // 3. 2004 Niigata local-gov variant: whitespace-delimited + 7-token timestamp (centiseconds)
        let niigata = "\
 SITE CODE= 65042 川口町川口                
 LAT.=    37.2675
 LON.=   138.8644
 SAMPLING RATE= 100Hz 
 UNIT  = gal(cm/s/s) 
INITIAL TIME = 2004 10 23 17 55 50 25
      NS        EW        UD 
   -0.002    -0.004     0.007
    0.004    -0.008     0.004
";
        let loaded = read_waveform_file(Path::new("EA231755_65042.csv"), niigata.as_bytes())
            .expect("niigata 2004");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "65042", "", "HNN"));
        let expected_utc = Utc
            .with_ymd_and_hms(2004, 10, 23, 8, 55, 50)
            .unwrap()
            .timestamp() as f64
            + 0.25;
        assert!((loaded.traces[0].start - expected_utc).abs() < 1e-6);
        assert_eq!(loaded.traces[2].data, vec![0.007, 0.004]);

        // 4. 2001 Geiyo zero-coord placeholder: LAT.= 0.0000 / LON.= 0.0000 must stay NaN (not epicenter!)
        let geiyo = "\
SITE CODE= 972北広島町有田（旧）        ,34.1317,132.6933, 46,6.7,36974.6443808, 11.71, 20.17
 LAT.=    0.0000
 LON.=    0.0000
 SAMPLING RATE= 100Hz 
 UNIT  = gal(cm/s/s) 
INITIAL TIME = 2001 03 24 15 27 50
 NS,EW,UD
0.086,-0.026,-0.026
";
        let loaded =
            read_waveform_file(Path::new("B3249721.csv"), geiyo.as_bytes()).expect("geiyo 2001");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "972", "", "HNN"));
        assert!(loaded.stations[0].lat.is_nan());
        assert!(loaded.stations[0].lon.is_nan());

        // 5. 2003 Tokachi single-digit month/hour + whitespace data
        let tokachi = "\
SITE CODE= 51567 幕別町本町 
LAT.= 42.9082 
LON.= 143.3563 
SAMPLING RATE= 100Hz 
UNIT  = gal(cm/s/s) 
INITIAL TIME = 2003 9 26 4 50 19 
          NS            EW            UD 
    0.000000      0.000000      0.000000   
    0.100000     -0.200000      0.300000   
";
        let loaded = read_waveform_file(Path::new("D9260450_51567.csv"), tokachi.as_bytes())
            .expect("tokachi 2003");
        assert_eq!(loaded.format, "JMA CSV");
        assert_eq!(loaded.traces[0].nslc, Nslc::new("JP", "51567", "", "HNN"));
        assert_eq!(loaded.traces[1].data, vec![0.0, -0.2]);
    }

    #[test]
    fn reads_real_jma_hyuganada_csv() {
        let p = Path::new("/Users/yuyu1015/Downloads/acc20240808000195028.csv");
        if p.exists() {
            let bytes = std::fs::read(p).expect("read local file");
            let loaded = read_waveform_file(p, &bytes).expect("decode real jma csv");
            assert_eq!(loaded.format, "JMA CSV");
            assert_eq!(loaded.traces.len(), 3);
            assert_eq!(loaded.traces[0].data.len(), 30_000);
            assert_eq!(loaded.stations[0].name, "日南市南郷町南町");
            assert!((loaded.stations[0].lat - 31.5337).abs() < 1e-6);
            assert!((loaded.stations[0].lon - 131.3717).abs() < 1e-6);
        }
    }
}
