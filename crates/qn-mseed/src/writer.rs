//! miniSEED 2 encoding: big-endian records with blockettes 1000 and 1001.
//!
//! Layout of every record: 48-byte fixed header, blockette 1000 at byte 48,
//! blockette 1001 at byte 56 (microsecond offset, timing quality 0), and —
//! only when the sample rate is not an exact ratio of 16-bit integers —
//! blockette 100 at byte 64. Data starts at byte 64 (128 with blockette 100),
//! always on a 64-byte boundary as Steim requires.

use crate::steim::{FRAME_LEN, encode_steim1, encode_steim2};
use crate::{Encoding, MseedError};
use qn_core::time::{civil_from_days, days_from_civil};
use qn_core::{Epoch, Nslc, Trace};

/// Options for [`write_trace`] and [`encode_int`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WriteOptions {
    /// Steim1, Steim2, Int16, Int32, Float32 or Float64.
    pub encoding: Encoding,
    /// Record length: a power of two from 128 to 65536 (512 and 4096 are usual).
    pub record_len: usize,
    /// Data quality indicator (`D`, `R`, `Q` or `M`).
    pub quality: char,
    /// Sequence number of the first record (wraps 999999 → 1).
    pub first_seq: u32,
}

impl Default for WriteOptions {
    /// Steim-2, 512-byte records, quality `D`, sequence from 1.
    fn default() -> Self {
        Self {
            encoding: Encoding::Steim2,
            record_len: 512,
            quality: 'D',
            first_seq: 1,
        }
    }
}

/// Samples to encode, in their storage type.
enum Samples<'a> {
    Int(&'a [i32]),
    Float(&'a [f32]),
}

impl Samples<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Int(v) => v.len(),
            Self::Float(v) => v.len(),
        }
    }
}

fn wrap_seq(x: u64) -> u64 {
    if x <= 999_999 {
        x
    } else {
        (x - 1) % 999_999 + 1
    }
}

/// Year and 1-based day of year for a count of days since 1970-01-01.
fn year_doy(days: i64) -> (i64, i64) {
    let (y, _, _) = civil_from_days(days);
    (y, days - days_from_civil(y, 1, 1) + 1)
}

/// BTIME bytes and the blockette 1001 microsecond offset for an epoch.
fn btime(t: Epoch) -> Result<([u8; 10], i8), MseedError> {
    let us = (t * 1e6).round();
    if !us.is_finite() {
        return Err(MseedError::Encode(format!("invalid start time {t}")));
    }
    let us = us as i64;
    let secs = us.div_euclid(1_000_000);
    let sub = us.rem_euclid(1_000_000);
    let (year, doy) = year_doy(secs.div_euclid(86_400));
    if !(1900..=2100).contains(&year) {
        return Err(MseedError::Encode(format!(
            "start year {year} outside 1900..=2100"
        )));
    }
    let sod = secs.rem_euclid(86_400);
    let mut b = [0u8; 10];
    b[0..2].copy_from_slice(&(year as u16).to_be_bytes());
    b[2..4].copy_from_slice(&(doy as u16).to_be_bytes());
    b[4] = (sod / 3600) as u8;
    b[5] = (sod / 60 % 60) as u8;
    b[6] = (sod % 60) as u8;
    b[8..10].copy_from_slice(&((sub / 100) as u16).to_be_bytes());
    Ok((b, (sub % 100) as i8))
}

/// SEED factor/multiplier for a rate, and whether it is exact.
pub(crate) fn rate_factors(rate: f64) -> (i16, i16, bool) {
    if rate <= 0.0 || !rate.is_finite() {
        return (0, 0, rate == 0.0);
    }
    let mut best = (0i64, 1i64, f64::INFINITY);
    for q in 1..=32_767i64 {
        let p = (rate * q as f64).round();
        if !(1.0..=32_767.0).contains(&p) {
            if p > 32_767.0 {
                break;
            }
            continue;
        }
        let err = (p / q as f64 - rate).abs();
        if err < best.2 {
            best = (p as i64, q, err);
            if err <= rate * 1e-12 {
                break;
            }
        }
    }
    let (p, q, err) = best;
    if p == 0 {
        // Below 1/32767 Hz: nothing representable.
        return (0, 0, false);
    }
    let exact = err <= rate * 1e-12;
    let (f, m) = if q == 1 {
        (p, 1)
    } else if p == 1 {
        (-q, 1)
    } else {
        (p, -q)
    };
    (f as i16, m as i16, exact)
}

fn check_code(s: &str, max: usize, what: &str) -> Result<(), MseedError> {
    if s.len() > max || !s.bytes().all(|c| (0x20..0x7f).contains(&c)) {
        return Err(MseedError::Encode(format!(
            "{what} code {s:?} is not ≤{max} ASCII characters"
        )));
    }
    Ok(())
}

fn pad(s: &str, n: usize) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.resize(n, b' ');
    v
}

fn validate(nslc: &Nslc, opts: &WriteOptions) -> Result<(), MseedError> {
    let len = opts.record_len;
    if !len.is_power_of_two() || !(128..=65_536).contains(&len) {
        return Err(MseedError::InvalidRecordLength(len));
    }
    if !matches!(opts.quality, 'D' | 'R' | 'Q' | 'M') {
        return Err(MseedError::Encode(format!(
            "quality {:?} is not D/R/Q/M",
            opts.quality
        )));
    }
    check_code(&nslc.net, 2, "network")?;
    check_code(&nslc.sta, 5, "station")?;
    check_code(&nslc.loc, 2, "location")?;
    check_code(&nslc.cha, 3, "channel")
}

/// Shared per-record header writer.
struct Header<'a> {
    nslc: &'a Nslc,
    quality: u8,
    encoding: Encoding,
    record_len: usize,
    factor: i16,
    mult: i16,
    b100: Option<f32>,
}

impl Header<'_> {
    fn data_offset(&self) -> usize {
        if self.b100.is_some() { 128 } else { 64 }
    }

    fn write(
        &self,
        seq: u64,
        start: Epoch,
        count: usize,
        frames: u8,
    ) -> Result<Vec<u8>, MseedError> {
        let (bt, usec) = btime(start)?;
        let mut r = vec![0u8; self.record_len];
        r[0..6].copy_from_slice(format!("{seq:06}").as_bytes());
        r[6] = self.quality;
        r[7] = b' ';
        r[8..13].copy_from_slice(&pad(&self.nslc.sta, 5));
        r[13..15].copy_from_slice(&pad(&self.nslc.loc, 2));
        r[15..18].copy_from_slice(&pad(&self.nslc.cha, 3));
        r[18..20].copy_from_slice(&pad(&self.nslc.net, 2));
        r[20..30].copy_from_slice(&bt);
        r[30..32].copy_from_slice(&(count as u16).to_be_bytes());
        r[32..34].copy_from_slice(&self.factor.to_be_bytes());
        r[34..36].copy_from_slice(&self.mult.to_be_bytes());
        r[39] = if self.b100.is_some() { 3 } else { 2 };
        r[44..46].copy_from_slice(&(self.data_offset() as u16).to_be_bytes());
        r[46..48].copy_from_slice(&48u16.to_be_bytes());
        // Blockette 1000.
        r[48..50].copy_from_slice(&1000u16.to_be_bytes());
        r[50..52].copy_from_slice(&56u16.to_be_bytes());
        r[52] = self.encoding.code();
        r[53] = 1;
        r[54] = self.record_len.trailing_zeros() as u8;
        // Blockette 1001.
        r[56..58].copy_from_slice(&1001u16.to_be_bytes());
        let next = if self.b100.is_some() { 64u16 } else { 0 };
        r[58..60].copy_from_slice(&next.to_be_bytes());
        r[61] = usec as u8;
        r[63] = frames;
        if let Some(rate) = self.b100 {
            r[64..66].copy_from_slice(&100u16.to_be_bytes());
            r[68..72].copy_from_slice(&rate.to_be_bytes());
        }
        Ok(r)
    }
}

/// Encodes one evenly sampled series; returns the bytes and record count.
fn encode_series(
    nslc: &Nslc,
    start: Epoch,
    rate: f64,
    samples: Samples<'_>,
    opts: &WriteOptions,
    first_seq: u64,
) -> Result<(Vec<u8>, u64), MseedError> {
    validate(nslc, opts)?;
    if !(rate > 0.0 && rate.is_finite()) {
        return Err(MseedError::Encode(format!(
            "sample rate {rate} must be positive"
        )));
    }
    let (factor, mult, exact) = rate_factors(rate);
    let hdr = Header {
        nslc,
        quality: opts.quality as u8,
        encoding: opts.encoding,
        record_len: opts.record_len,
        factor,
        mult,
        b100: (!exact).then_some(rate as f32),
    };
    let off = hdr.data_offset();
    let space = opts.record_len.saturating_sub(off);
    let n = samples.len();
    let ints: Vec<i32>;
    let floats: Vec<f32>;
    let (ints, floats): (&[i32], &[f32]) = match (&samples, opts.encoding) {
        (Samples::Int(v), Encoding::Float32) => {
            floats = v.iter().map(|&x| x as f32).collect();
            (&[], &floats)
        }
        (Samples::Int(v), Encoding::Float64) => (v, &[]),
        (Samples::Int(v), _) => (v, &[]),
        (Samples::Float(v), Encoding::Float32 | Encoding::Float64) => (&[], v),
        (Samples::Float(v), _) => {
            ints = v
                .iter()
                .map(|&x| {
                    let r = (x as f64).round();
                    if (i32::MIN as f64..=i32::MAX as f64).contains(&r) {
                        Ok(r as i32)
                    } else {
                        Err(MseedError::Encode(format!(
                            "sample {x} outside the i32 range"
                        )))
                    }
                })
                .collect::<Result<_, _>>()?;
            (&ints, &[])
        }
    };
    let mut out = Vec::new();
    let mut done = 0usize;
    let mut nrec = 0u64;
    let mut prev = ints.first().copied().unwrap_or(0);
    while done < n {
        let t = start + done as f64 / rate;
        let seq = wrap_seq(first_seq + nrec);
        let (count, frames, data): (usize, u8, Vec<u8>) = match opts.encoding {
            Encoding::Steim1 | Encoding::Steim2 => {
                let frames = space / FRAME_LEN;
                // A record holds at most 15 words × 7 differences per frame.
                // The +7 keeps every look-ahead of the packer inside the
                // slice, so the packing is the same as with the whole series.
                let cap = frames * 16 * 7 + 7;
                let chunk = &ints[done..(done + cap.min(65_535)).min(n)];
                let (bytes, used) = if opts.encoding == Encoding::Steim1 {
                    encode_steim1(chunk, prev, frames)?
                } else {
                    encode_steim2(chunk, prev, frames)?
                };
                if used == 0 {
                    return Err(MseedError::Encode(
                        "record too small for one Steim frame".into(),
                    ));
                }
                prev = chunk[used - 1];
                (used, (bytes.len() / FRAME_LEN).min(255) as u8, bytes)
            }
            Encoding::Int16 => {
                let k = (space / 2).min(n - done).min(65_535);
                let mut d = Vec::with_capacity(k * 2);
                for &x in &ints[done..done + k] {
                    let v = i16::try_from(x).map_err(|_| {
                        MseedError::Encode(format!("sample {x} outside the i16 range"))
                    })?;
                    d.extend_from_slice(&v.to_be_bytes());
                }
                (k, 0, d)
            }
            Encoding::Int32 => {
                let k = (space / 4).min(n - done).min(65_535);
                (
                    k,
                    0,
                    ints[done..done + k]
                        .iter()
                        .flat_map(|x| x.to_be_bytes())
                        .collect(),
                )
            }
            Encoding::Float32 => {
                let k = (space / 4).min(n - done).min(65_535);
                (
                    k,
                    0,
                    floats[done..done + k]
                        .iter()
                        .flat_map(|x| x.to_be_bytes())
                        .collect(),
                )
            }
            Encoding::Float64 => {
                let k = (space / 8).min(n - done).min(65_535);
                let d = if floats.is_empty() {
                    ints[done..done + k]
                        .iter()
                        .flat_map(|&x| (x as f64).to_be_bytes())
                        .collect()
                } else {
                    floats[done..done + k]
                        .iter()
                        .flat_map(|&x| (x as f64).to_be_bytes())
                        .collect()
                };
                (k, 0, d)
            }
            other => {
                return Err(MseedError::Encode(format!("cannot write {other} samples")));
            }
        };
        if count == 0 {
            return Err(MseedError::Encode("record too small for one sample".into()));
        }
        let mut rec = hdr.write(seq, t, count, frames)?;
        rec[off..off + data.len()].copy_from_slice(&data);
        out.extend_from_slice(&rec);
        done += count;
        nrec += 1;
    }
    Ok((out, nrec))
}

/// Encodes integer samples exactly (Steim1/2, Int16, Int32; Float32/Float64
/// convert). Empty input gives an empty Vec.
pub fn encode_int(
    nslc: &Nslc,
    start: Epoch,
    rate: f64,
    samples: &[i32],
    opts: &WriteOptions,
) -> Result<Vec<u8>, MseedError> {
    if samples.is_empty() {
        validate(nslc, opts)?;
        return Ok(Vec::new());
    }
    Ok(encode_series(
        nslc,
        start,
        rate,
        Samples::Int(samples),
        opts,
        opts.first_seq as u64,
    )?
    .0)
}

fn write_trace_seq(
    trace: &Trace,
    opts: &WriteOptions,
    first_seq: u64,
) -> Result<(Vec<u8>, u64), MseedError> {
    validate(&trace.nslc, opts)?;
    let mut out = Vec::new();
    let mut nrec = 0u64;
    let mut i = 0usize;
    let d = trace.data.read(0..trace.len());
    while i < d.len() {
        if !d[i].is_finite() {
            i += 1;
            continue;
        }
        let j = d[i..]
            .iter()
            .position(|v| !v.is_finite())
            .map_or(d.len(), |k| i + k);
        let start = trace.start + i as f64 / trace.rate;
        let (bytes, n) = encode_series(
            &trace.nslc,
            start,
            trace.rate,
            Samples::Float(&d[i..j]),
            opts,
            first_seq + nrec,
        )?;
        out.extend_from_slice(&bytes);
        nrec += n;
        i = j;
    }
    Ok((out, nrec))
}

/// Encodes a trace. Integer encodings round each sample to the nearest
/// integer (error if outside the encoding's range). Non-finite samples (NaN
/// gap fill) are not written: each run of finite samples becomes its own
/// series of records with its own start time.
pub fn write_trace(trace: &Trace, opts: &WriteOptions) -> Result<Vec<u8>, MseedError> {
    Ok(write_trace_seq(trace, opts, opts.first_seq as u64)?.0)
}

/// Encodes several traces back to back with quality `D` and sequence
/// numbers continuing from 1 across traces.
pub fn write_traces(
    traces: &[Trace],
    encoding: Encoding,
    record_len: usize,
) -> Result<Vec<u8>, MseedError> {
    let opts = WriteOptions {
        encoding,
        record_len,
        ..WriteOptions::default()
    };
    let mut out = Vec::new();
    let mut seq = 1u64;
    for t in traces {
        let (b, n) = write_trace_seq(t, &opts, seq)?;
        out.extend_from_slice(&b);
        seq += n;
    }
    Ok(out)
}

/// Encodes text as ASCII (encoding 0) records with sample rate 0, as used
/// for log channels and SeedLink INFO responses. Text is split at character
/// boundaries; every record but the last is full.
pub fn write_text(
    nslc: &Nslc,
    start: Epoch,
    text: &str,
    record_len: usize,
    first_seq: u32,
) -> Result<Vec<u8>, MseedError> {
    let opts = WriteOptions {
        encoding: Encoding::Text,
        record_len,
        quality: 'D',
        first_seq,
    };
    validate(nslc, &opts)?;
    let hdr = Header {
        nslc,
        quality: b'D',
        encoding: Encoding::Text,
        record_len,
        factor: 0,
        mult: 0,
        b100: None,
    };
    let cap = record_len - hdr.data_offset();
    let mut out = Vec::new();
    let mut rest = text;
    let mut n = 0u64;
    while !rest.is_empty() {
        let mut k = rest.len().min(cap);
        while !rest.is_char_boundary(k) {
            k -= 1;
        }
        if k == 0 {
            return Err(MseedError::Encode(
                "record too small for one character".into(),
            ));
        }
        let mut rec = hdr.write(wrap_seq(first_seq as u64 + n), start, k, 0)?;
        rec[64..64 + k].copy_from_slice(&rest.as_bytes()[..k]);
        out.extend_from_slice(&rec);
        rest = &rest[k..];
        n += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_factor_choices() {
        assert_eq!(rate_factors(100.0), (100, 1, true));
        assert_eq!(rate_factors(40.0), (40, 1, true));
        assert_eq!(rate_factors(1.0), (1, 1, true));
        assert_eq!(rate_factors(0.1), (-10, 1, true));
        assert_eq!(rate_factors(0.05), (-20, 1, true));
        assert_eq!(rate_factors(2.0 / 3.0), (2, -3, true));
        assert_eq!(rate_factors(19.99), (1999, -100, true));
        let (_, _, exact) = rate_factors(20.000_001_907_348_633);
        assert!(!exact);
        assert_eq!(rate_factors(0.0), (0, 0, true));
        assert_eq!(rate_factors(1e-6), (0, 0, false));
        for r in [100.0, 0.1, 2.0 / 3.0, 19.99, 250.0, 0.001] {
            let (f, m, exact) = rate_factors(r);
            assert!(exact, "{r}");
            assert_eq!(crate::v2::rate_from_factors(f, m), r, "{r}");
        }
    }

    #[test]
    fn btime_splits_microseconds() {
        // 2024-04-02T23:58:09.123456Z
        let t = qn_core::time::from_ymdhms(2024, 4, 2, 23, 58, 9.0) + 0.123_456;
        let (b, us) = btime(t).unwrap();
        assert_eq!(&b[0..4], &[0x07, 0xe8, 0x00, 93]);
        assert_eq!(&b[4..7], &[23, 58, 9]);
        assert_eq!(u16::from_be_bytes([b[8], b[9]]), 1234);
        assert_eq!(us, 56);
        assert!(btime(-1e12).is_err());
        assert!(btime(f64::NAN).is_err());
        assert_eq!(year_doy(-1), (1969, 365));
        assert_eq!(year_doy(0), (1970, 1));
        assert_eq!(year_doy(365 + 365 + 365), (1972, 366));
        assert_eq!(year_doy(365 + 365 + 366), (1973, 1));
        assert_eq!(year_doy(-366), (1968, 366));
    }

    /// Verbatim copy of `year_doy` before it used qn-core's calendar.
    fn old_year_doy(mut days: i64) -> (i64, i64) {
        let is_leap = |y: i64| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let mut y = 1970;
        let len = |y| if is_leap(y) { 366 } else { 365 };
        while days < 0 {
            y -= 1;
            days += len(y);
        }
        while days >= len(y) {
            days -= len(y);
            y += 1;
        }
        (y, days + 1)
    }

    #[test]
    fn year_doy_matches_the_day_by_day_walk() {
        // 1641-08-26 to 2298-07-07: every day BTIME can carry and more.
        for days in -120_000..=120_000 {
            assert_eq!(year_doy(days), old_year_doy(days), "{days}");
        }
    }

    #[test]
    fn seq_wraps() {
        assert_eq!(wrap_seq(1), 1);
        assert_eq!(wrap_seq(999_999), 999_999);
        assert_eq!(wrap_seq(1_000_000), 1);
        assert_eq!(wrap_seq(1_000_001), 2);
        assert_eq!(wrap_seq(0), 0);
    }
}
