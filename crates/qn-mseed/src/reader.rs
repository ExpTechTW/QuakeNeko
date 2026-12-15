//! Decoding whole buffers: record iteration and merging into traces.

use crate::{MseedError, Record, v2, v3};
use qn_core::{Nslc, Trace, TraceBuffer};
use std::collections::BTreeMap;

/// Decodes the single miniSEED 2 or 3 record at the start of `buf`.
///
/// A miniSEED 2 record without blockette 1000 is assumed to extend to the
/// next valid header at a 128-byte multiple, or to the end of `buf`.
pub fn decode(buf: &[u8]) -> Result<Record, MseedError> {
    if buf.starts_with(b"MS\x03") {
        v3::decode_v3(buf)
    } else {
        v2::decode_v2(buf, None)
    }
}

/// Iterator over the records in a buffer; see [`records`].
#[derive(Clone, Debug)]
pub struct Records<'a> {
    buf: &'a [u8],
    pos: usize,
    done: bool,
}

/// Iterates over every record in `buf`, which may hold miniSEED 2 and 3
/// records of mixed lengths. Garbage and zero padding between records are
/// skipped. A record with a valid header that fails to decode yields one
/// `Err` and iteration resumes after it; a record cut off by the end of the
/// buffer yields `Err(Truncated)` and ends the iteration.
pub fn records(buf: &[u8]) -> Records<'_> {
    Records {
        buf,
        pos: 0,
        done: false,
    }
}

impl Records<'_> {
    /// Byte offset of the next record to examine.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Whether `rest` (shorter than a full header) looks like the start of
    /// a record rather than padding.
    fn partial_header(rest: &[u8]) -> bool {
        if rest.starts_with(b"MS\x03") {
            return true;
        }
        rest.len() >= 8
            && rest[..6].iter().all(|c| c.is_ascii_digit())
            && matches!(rest[6], b'D' | b'R' | b'Q' | b'M')
            && matches!(rest[7], b' ' | 0)
    }
}

impl Iterator for Records<'_> {
    type Item = Result<Record, MseedError>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done && self.pos < self.buf.len() {
            let rest = &self.buf[self.pos..];
            if v3::looks_like_v3(rest) {
                let Some(len) = v3::record_length(rest) else {
                    self.pos += 1;
                    continue;
                };
                if len > rest.len() {
                    self.done = true;
                    return Some(Err(MseedError::Truncated {
                        need: len,
                        have: rest.len(),
                    }));
                }
                self.pos += len;
                return Some(v3::decode_v3(&rest[..len]));
            }
            if v2::looks_like_v2(rest) {
                let len = match v2::record_length(rest) {
                    Ok(Some(len)) => len,
                    Ok(None) => v2::infer_length(rest),
                    Err(e) => {
                        // Unknown extent: rescan from the next byte.
                        self.pos += 1;
                        return Some(Err(e));
                    }
                };
                if len > rest.len() {
                    self.done = true;
                    return Some(Err(MseedError::Truncated {
                        need: len,
                        have: rest.len(),
                    }));
                }
                self.pos += len;
                return Some(v2::decode_v2(&rest[..len], Some(len)));
            }
            let short = rest.len() < v2::FIXED_HEADER_LEN.max(v3::FIXED_HEADER_LEN);
            if short && Self::partial_header(rest) {
                self.done = true;
                return Some(Err(MseedError::Truncated {
                    need: v2::FIXED_HEADER_LEN,
                    have: rest.len(),
                }));
            }
            self.pos += 1;
        }
        None
    }
}

/// Decodes every record in `buf` and merges the samples per stream with a
/// [`TraceBuffer`] (contiguous records join, repeated samples are dropped).
///
/// Returns the merged segments sorted by stream and start time. Text records
/// and undecodable records are skipped (logged at `warn`). Empty input gives
/// an empty Vec; non-empty input without a single decodable record returns
/// the first error (or [`MseedError::NotMiniSeed`]). Samples are `f32`, so
/// integer counts beyond ±2^24 are rounded.
pub fn read_traces(buf: &[u8]) -> Result<Vec<Trace>, MseedError> {
    if buf.is_empty() {
        return Ok(Vec::new());
    }
    let mut streams: BTreeMap<Nslc, TraceBuffer> = BTreeMap::new();
    let mut first_err = None;
    let mut decoded = 0usize;
    for r in records(buf) {
        match r {
            Ok(rec) => {
                decoded += 1;
                if let Some(t) = rec.to_trace() {
                    streams
                        .entry(t.nslc.clone())
                        .or_insert_with(|| TraceBuffer::new(None))
                        .insert(t);
                }
            }
            Err(e) => {
                log::warn!("skipping undecodable miniSEED record: {e}");
                first_err.get_or_insert(e);
            }
        }
    }
    if decoded == 0 {
        return Err(first_err.unwrap_or(MseedError::NotMiniSeed));
    }
    Ok(streams
        .into_values()
        .flat_map(TraceBuffer::into_segments)
        .collect())
}
