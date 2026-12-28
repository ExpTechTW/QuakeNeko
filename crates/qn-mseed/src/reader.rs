//! Decoding whole buffers: record iteration and merging into traces.

use crate::{MseedError, Record, sid_to_nslc, v2, v3};
use qn_core::{Nslc, Trace, TraceBuffer};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};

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

/// Decodes the record that takes up `record`.
fn decode_whole(record: &[u8]) -> Result<Record, MseedError> {
    if v3::looks_like_v3(record) {
        v3::decode_v3(record)
    } else {
        v2::decode_v2(record, Some(record.len()))
    }
}

/// Iterator over the records in a buffer; see [`records`].
#[derive(Clone, Debug)]
pub struct Records<'a> {
    extents: Extents<'a>,
}

/// The bytes of each record in a buffer, not decoded.
#[derive(Clone, Debug)]
struct Extents<'a> {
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
        extents: extents(buf),
    }
}

fn extents(buf: &[u8]) -> Extents<'_> {
    Extents {
        buf,
        pos: 0,
        done: false,
    }
}

impl Records<'_> {
    /// Byte offset of the next record to examine.
    pub fn position(&self) -> usize {
        self.extents.pos
    }
}

impl Iterator for Records<'_> {
    type Item = Result<Record, MseedError>;

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.extents.next()?.and_then(decode_whole))
    }
}

impl Extents<'_> {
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

impl<'a> Iterator for Extents<'a> {
    type Item = Result<&'a [u8], MseedError>;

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
                return Some(Ok(&rest[..len]));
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
                return Some(Ok(&rest[..len]));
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
    let streams = Streams::of(buf);
    let read = streams.records.iter().map(|r| read_stream(r)).collect();
    streams.finish(buf, read)
}

/// [`read_traces`] for waveforms that are kept: each stream's samples are
/// packed ([`qn_core::Samples::pack`]) before most of the others are decoded,
/// so those of a whole file are never in memory unpacked. Several streams
/// are read at a time.
pub fn read_traces_packed(buf: &[u8]) -> Result<Vec<Trace>, MseedError> {
    let streams = Streams::of(buf);
    let pack = |mut stream: Stream| {
        stream.held.pack();
        stream
    };
    let read = streams.records.par_iter().map(|r| pack(read_stream(r)));
    let read = read.collect();
    streams.finish(buf, read)
}

/// A record's number in the buffer and its bytes.
type Numbered<'a> = (usize, &'a [u8]);

/// The records of a buffer, by stream.
struct Streams<'a> {
    /// Each stream's records in the buffer's order.
    records: Vec<Vec<Numbered<'a>>>,
    /// Where a stream is in `records`. `None`: records that name none.
    by_name: BTreeMap<Option<Nslc>, usize>,
    /// The first stretch that looks like a record and has no end.
    first_err: Option<(usize, MseedError)>,
}

impl<'a> Streams<'a> {
    fn of(buf: &'a [u8]) -> Self {
        let mut out = Streams {
            records: Vec::new(),
            by_name: BTreeMap::new(),
            first_err: None,
        };
        // By the bytes that name it: the records of a stream are many.
        let mut known: HashMap<(bool, &[u8]), usize> = HashMap::new();
        for (number, record) in extents(buf).enumerate() {
            match record {
                Ok(record) => {
                    let v3 = v3::looks_like_v3(record);
                    let name = if v3 {
                        v3::sid_bytes(record)
                    } else {
                        // Too short for a header: it will not decode.
                        record.get(v2::CODES).unwrap_or_default()
                    };
                    let at = *known.entry((v3, name)).or_insert_with(|| {
                        let nslc = if v3 {
                            sid_to_nslc(&v3::sid_text(name)).ok()
                        } else {
                            (!name.is_empty()).then(|| v2::codes_nslc(name))
                        };
                        *out.by_name.entry(nslc).or_insert_with(|| {
                            out.records.push(Vec::new());
                            out.records.len() - 1
                        })
                    });
                    out.records[at].push((number, record));
                }
                Err(e) => {
                    log::warn!("skipping undecodable miniSEED record: {e}");
                    out.first_err.get_or_insert((number, e));
                }
            }
        }
        out
    }

    /// The traces by stream, `read` being what each of `records` gave.
    fn finish(self, buf: &[u8], mut read: Vec<Stream>) -> Result<Vec<Trace>, MseedError> {
        if !buf.is_empty() && read.iter().all(|stream| stream.decoded == 0) {
            let errors = read.into_iter().filter_map(|stream| stream.first_err);
            let first = errors
                .chain(self.first_err)
                .min_by_key(|(number, _)| *number);
            return Err(first.map_or(MseedError::NotMiniSeed, |(_, e)| e));
        }
        Ok(self
            .by_name
            .into_values()
            .flat_map(|at| std::mem::take(&mut read[at].held).into_segments())
            .collect())
    }
}

/// What the records of one stream gave.
struct Stream {
    held: TraceBuffer,
    decoded: usize,
    first_err: Option<(usize, MseedError)>,
}

fn read_stream(records: &[Numbered<'_>]) -> Stream {
    let mut out = Stream {
        held: TraceBuffer::new(None),
        decoded: 0,
        first_err: None,
    };
    for &(number, record) in records {
        match decode_whole(record) {
            Ok(record) => {
                out.decoded += 1;
                if let Some(trace) = record.to_trace() {
                    out.held.insert(trace);
                }
            }
            Err(e) => {
                log::warn!("skipping undecodable miniSEED record: {e}");
                out.first_err.get_or_insert((number, e));
            }
        }
    }
    out
}
