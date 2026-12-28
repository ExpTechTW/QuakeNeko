//! miniSEED 2 (SEED 2.4 data-only records) decoding.

use crate::bytes::{f32_at, i16_at, i32_at, u16_at};
use crate::steim::{decode_steim1, decode_steim2};
use crate::{DecodeWarning, Encoding, Header, MseedError, Payload, Record, V2Header};
use qn_core::Nslc;
use qn_core::time::from_year_doy;
use std::borrow::Cow;
use std::ops::Range;

/// Fixed section of data header length.
pub(crate) const FIXED_HEADER_LEN: usize = 48;
/// Largest record length accepted (2^16).
pub(crate) const MAX_RECORD_LEN: usize = 1 << 16;
/// Smallest record length accepted (2^7).
pub(crate) const MIN_RECORD_LEN: usize = 1 << 7;

fn plausible_btime(h: &[u8], big: bool) -> bool {
    let (Some(year), Some(doy), Some(frac)) =
        (u16_at(h, 20, big), u16_at(h, 22, big), u16_at(h, 28, big))
    else {
        return false;
    };
    (1900..=2100).contains(&year)
        && (1..=366).contains(&doy)
        && h[24] <= 23
        && h[25] <= 59
        && h[26] <= 60
        && frac <= 9999
}

/// The header byte order: big-endian unless only the little-endian reading
/// of BTIME is plausible. `None` if neither is.
pub(crate) fn header_order(h: &[u8]) -> Option<bool> {
    if h.len() < FIXED_HEADER_LEN {
        return None;
    }
    if plausible_btime(h, true) {
        Some(true)
    } else if plausible_btime(h, false) {
        Some(false)
    } else {
        None
    }
}

/// Strict check that `buf` starts with a miniSEED 2 fixed header.
pub(crate) fn looks_like_v2(buf: &[u8]) -> bool {
    v2_header_order(buf).is_some()
}

/// The header byte order ([`header_order`]) when `buf` starts with a
/// miniSEED 2 fixed header ([`looks_like_v2`]), else `None`.
fn v2_header_order(buf: &[u8]) -> Option<bool> {
    let h = buf.get(..FIXED_HEADER_LEN)?;
    let fields = h[..6]
        .iter()
        .all(|&c| c.is_ascii_digit() || c == b' ' || c == 0)
        && matches!(h[6], b'D' | b'R' | b'Q' | b'M')
        && matches!(h[7], b' ' | 0)
        && h[8..20]
            .iter()
            .all(|&c| c == 0 || (0x20..0x7f).contains(&c));
    if fields { header_order(h) } else { None }
}

/// A header code: the bytes as text, spaces and NULs trimmed off both ends.
fn code(bytes: &[u8]) -> Cow<'_, str> {
    fn trim(s: &str) -> &str {
        s.trim_matches(|c: char| c == ' ' || c == '\0')
    }
    match String::from_utf8_lossy(bytes) {
        Cow::Borrowed(s) => Cow::Borrowed(trim(s)),
        Cow::Owned(s) => Cow::Owned(trim(&s).to_owned()),
    }
}

/// The bytes of a header that name the stream.
pub(crate) const CODES: Range<usize> = 8..20;

/// The stream that the bytes at [`CODES`] name.
pub(crate) fn codes_nslc(codes: &[u8]) -> Nslc {
    Nslc::new(
        &code(&codes[10..12]),
        &code(&codes[..5]),
        &code(&codes[5..7]),
        &code(&codes[7..10]),
    )
}

/// Fields from the blockette chain.
#[derive(Default)]
struct Blockettes {
    types: Vec<u16>,
    encoding: Option<u8>,
    data_big: Option<bool>,
    record_len: Option<usize>,
    timing_quality: Option<u8>,
    microseconds: i8,
    rate: Option<f64>,
}

fn walk_blockettes(buf: &[u8], big: bool) -> Result<Blockettes, MseedError> {
    let mut out = Blockettes::default();
    let mut off = u16_at(buf, 46, big).unwrap_or(0) as usize;
    let declared = buf.get(39).copied().unwrap_or(0) as usize;
    let mut last = 0usize;
    while off != 0 {
        if off < FIXED_HEADER_LEN || off <= last {
            return Err(MseedError::InvalidHeader(format!(
                "blockette offset {off} out of order"
            )));
        }
        if out.types.len() > declared.max(8) + 8 {
            return Err(MseedError::InvalidHeader("too many blockettes".into()));
        }
        let (Some(kind), Some(next)) = (u16_at(buf, off, big), u16_at(buf, off + 2, big)) else {
            return Err(MseedError::Truncated {
                need: off + 4,
                have: buf.len(),
            });
        };
        let need = |n: usize| -> Result<&[u8], MseedError> {
            buf.get(off..off + n).ok_or(MseedError::Truncated {
                need: off + n,
                have: buf.len(),
            })
        };
        match kind {
            1000 => {
                let b = need(8)?;
                out.encoding = Some(b[4]);
                out.data_big = Some(b[5] != 0);
                let exp = b[6] as u32;
                let len = 1usize.checked_shl(exp).filter(|_| exp < 32).unwrap_or(0);
                if !(MIN_RECORD_LEN..=MAX_RECORD_LEN).contains(&len) {
                    return Err(MseedError::InvalidRecordLength(len));
                }
                out.record_len = Some(len);
            }
            1001 => {
                let b = need(8)?;
                out.timing_quality = Some(b[4]);
                out.microseconds = b[5] as i8;
            }
            100 => {
                need(12)?;
                let r = f32_at(buf, off + 4, big).unwrap_or(f32::NAN) as f64;
                if r.is_finite() && r >= 0.0 {
                    out.rate = Some(r);
                }
            }
            _ => {}
        }
        out.types.push(kind);
        last = off;
        off = next as usize;
    }
    Ok(out)
}

/// The record length from blockette 1000, if the header has one.
pub(crate) fn record_length(buf: &[u8]) -> Result<Option<usize>, MseedError> {
    let big = header_order(buf).ok_or(MseedError::NotMiniSeed)?;
    Ok(walk_blockettes(buf, big)?.record_len)
}

/// Guesses the length of a record without blockette 1000: the distance to
/// the next valid header at a 128-byte multiple, else the rest of the buffer
/// (at most [`MAX_RECORD_LEN`]).
pub(crate) fn infer_length(buf: &[u8]) -> usize {
    let mut len = MIN_RECORD_LEN;
    while len < buf.len() && len <= MAX_RECORD_LEN {
        let rest = &buf[len..];
        if looks_like_v2(rest) || crate::v3::looks_like_v3(rest) {
            return len;
        }
        len += MIN_RECORD_LEN;
    }
    buf.len().min(MAX_RECORD_LEN)
}

/// SEED sample rate from factor and multiplier.
pub(crate) fn rate_from_factors(factor: i16, mult: i16) -> f64 {
    let (f, m) = (factor as f64, mult as f64);
    match (factor, mult) {
        (0, _) | (_, 0) => 0.0,
        (f0, m0) if f0 > 0 && m0 > 0 => f * m,
        (f0, _) if f0 > 0 => -f / m,
        (_, m0) if m0 > 0 => -m / f,
        _ => 1.0 / (f * m),
    }
}

/// Decodes the miniSEED 2 record at the start of `buf`.
///
/// `len_hint` is the record length to assume when there is no blockette 1000.
pub(crate) fn decode_v2(buf: &[u8], len_hint: Option<usize>) -> Result<Record, MseedError> {
    if buf.len() < FIXED_HEADER_LEN {
        return Err(MseedError::Truncated {
            need: FIXED_HEADER_LEN,
            have: buf.len(),
        });
    }
    let big = v2_header_order(buf).ok_or(MseedError::NotMiniSeed)?;
    let rd16 = |o| u16_at(buf, o, big).unwrap_or(0);
    let blk = walk_blockettes(buf, big)?;
    let record_len = blk
        .record_len
        .or(len_hint)
        .unwrap_or_else(|| infer_length(buf));
    if record_len > buf.len() {
        return Err(MseedError::Truncated {
            need: record_len,
            have: buf.len(),
        });
    }
    if record_len < FIXED_HEADER_LEN {
        return Err(MseedError::InvalidRecordLength(record_len));
    }
    let rec = &buf[..record_len];

    let seq_txt = code(&rec[..6]);
    let seq = if !seq_txt.is_empty() && seq_txt.bytes().all(|c| c.is_ascii_digit()) {
        seq_txt.parse().ok()
    } else {
        None
    };
    let nslc = codes_nslc(&rec[CODES]);
    let year = rd16(20) as i32;
    let doy = rd16(22) as u32;
    let frac = rd16(28) as i64;
    let count = rd16(30) as usize;
    let factor = i16_at(rec, 32, big).unwrap_or(0);
    let mult = i16_at(rec, 34, big).unwrap_or(0);
    let activity = rec[36];
    let time_correction = i32_at(rec, 40, big).unwrap_or(0);
    let data_offset = rd16(44) as usize;

    let correction_applied = time_correction != 0 && activity & 0x02 == 0;
    let mut sub_us = frac * 100 + blk.microseconds as i64;
    if correction_applied {
        sub_us += time_correction as i64 * 100;
    }
    let start = from_year_doy(year, doy, rec[24] as u32, rec[25] as u32, rec[26] as f64)
        + sub_us as f64 * 1e-6;
    let rate = blk.rate.unwrap_or_else(|| rate_from_factors(factor, mult));

    let enc_code = blk.encoding.unwrap_or(Encoding::Steim1.code());
    let encoding =
        Encoding::from_code(enc_code).ok_or(MseedError::UnsupportedEncoding(enc_code))?;
    let data_big = blk.data_big.unwrap_or(big);
    let mut warnings = Vec::new();
    let payload = if count == 0 {
        empty_payload(encoding)
    } else {
        if data_offset < FIXED_HEADER_LEN || data_offset > record_len {
            return Err(MseedError::InvalidHeader(format!(
                "data offset {data_offset} outside record of {record_len} bytes"
            )));
        }
        decode_payload(
            &rec[data_offset..],
            encoding,
            count,
            data_big,
            &mut warnings,
        )?
    };

    Ok(Record {
        nslc,
        start,
        rate,
        seq,
        encoding,
        record_len,
        sample_count: count,
        payload,
        header: Header::V2(V2Header {
            quality: rec[6] as char,
            activity_flags: activity,
            io_flags: rec[37],
            quality_flags: rec[38],
            time_correction,
            correction_applied,
            timing_quality: blk.timing_quality,
            microseconds: blk.microseconds,
            big_endian: big,
            data_big_endian: data_big,
            blockettes: blk.types,
        }),
        warnings,
    })
}

pub(crate) fn empty_payload(encoding: Encoding) -> Payload {
    match encoding {
        Encoding::Text => Payload::Text(String::new()),
        Encoding::Float32 => Payload::Float(Vec::new()),
        Encoding::Float64 => Payload::Double(Vec::new()),
        _ => Payload::Int(Vec::new()),
    }
}

/// The first `count` samples of `N` bytes each in `data`, which holds them.
fn fixed<const N: usize, T>(data: &[u8], count: usize, read: impl Fn([u8; N]) -> T) -> Vec<T> {
    data.as_chunks::<N>().0[..count]
        .iter()
        .map(|&b| read(b))
        .collect()
}

/// Decodes `count` samples from a data section.
pub(crate) fn decode_payload(
    data: &[u8],
    encoding: Encoding,
    count: usize,
    big: bool,
    warnings: &mut Vec<DecodeWarning>,
) -> Result<Payload, MseedError> {
    if let Some(size) = encoding.sample_size() {
        let need = count.saturating_mul(size);
        if need > data.len() {
            return Err(MseedError::Truncated {
                need,
                have: data.len(),
            });
        }
    }
    Ok(match encoding {
        Encoding::Text => Payload::Text(String::from_utf8_lossy(&data[..count]).into_owned()),
        Encoding::Int16 => Payload::Int(fixed(data, count, |b| {
            i32::from(if big {
                i16::from_be_bytes(b)
            } else {
                i16::from_le_bytes(b)
            })
        })),
        Encoding::Int24 => Payload::Int(fixed(data, count, |[a, b, c]| {
            let w = if big { [a, b, c, 0] } else { [c, b, a, 0] };
            i32::from_be_bytes(w) >> 8
        })),
        Encoding::Int32 => Payload::Int(fixed(data, count, |b| {
            if big {
                i32::from_be_bytes(b)
            } else {
                i32::from_le_bytes(b)
            }
        })),
        Encoding::Float32 => Payload::Float(fixed(data, count, |b| {
            if big {
                f32::from_be_bytes(b)
            } else {
                f32::from_le_bytes(b)
            }
        })),
        Encoding::Float64 => Payload::Double(fixed(data, count, |b| {
            if big {
                f64::from_be_bytes(b)
            } else {
                f64::from_le_bytes(b)
            }
        })),
        Encoding::Steim1 | Encoding::Steim2 => {
            let (v, w) = if encoding == Encoding::Steim1 {
                decode_steim1(data, count, big)?
            } else {
                decode_steim2(data, count, big)?
            };
            warnings.extend(w);
            Payload::Int(v)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_factor_multiplier_rules() {
        assert_eq!(rate_from_factors(40, 1), 40.0);
        assert_eq!(rate_from_factors(20, 5), 100.0);
        assert_eq!(rate_from_factors(32760, -1638), 20.0);
        assert_eq!(rate_from_factors(1, -10), 0.1);
        assert_eq!(rate_from_factors(-10, 1), 0.1);
        assert_eq!(rate_from_factors(-3, 2), 2.0 / 3.0);
        assert_eq!(rate_from_factors(-10, -10), 0.01);
        assert_eq!(rate_from_factors(0, 1), 0.0);
        assert_eq!(rate_from_factors(5, 0), 0.0);
    }

    #[test]
    fn header_checks() {
        let mut h = [0u8; 48];
        assert!(!looks_like_v2(&h));
        h[..8].copy_from_slice(b"000001D ");
        h[20..22].copy_from_slice(&2024u16.to_be_bytes());
        h[22..24].copy_from_slice(&93u16.to_be_bytes());
        assert!(looks_like_v2(&h));
        assert_eq!(header_order(&h), Some(true));
        // Little-endian BTIME.
        h[20..22].copy_from_slice(&2024u16.to_le_bytes());
        h[22..24].copy_from_slice(&93u16.to_le_bytes());
        assert_eq!(header_order(&h), Some(false));
        // Implausible hour.
        h[24] = 24;
        assert!(!looks_like_v2(&h));
        h[24] = 0;
        h[6] = b'X';
        assert!(!looks_like_v2(&h));
        h[6] = b'R';
        h[0] = b'A';
        assert!(!looks_like_v2(&h));
        h[0] = b' ';
        assert!(looks_like_v2(&h));
        h[9] = 0x01;
        assert!(!looks_like_v2(&h), "control characters in codes");
        assert!(!looks_like_v2(&h[..47]));
        assert_eq!(header_order(&h[..40]), None);
    }

    #[test]
    fn fixed_width_samples_in_both_byte_orders() {
        let decode = |bytes: &[u8], count, encoding, big| {
            decode_payload(bytes, encoding, count, big, &mut Vec::new()).unwrap()
        };
        // Bytes behind the last sample are padding.
        let int24 = [0x01, 0x02, 0x03, 0xff, 0xff, 0xfe, 0x80, 0x00, 0x00, 0x7f];
        assert_eq!(
            decode(&int24, 3, Encoding::Int24, true),
            Payload::Int(vec![0x01_02_03, -2, -0x80_00_00])
        );
        assert_eq!(
            decode(&int24, 3, Encoding::Int24, false),
            Payload::Int(vec![0x03_02_01, -0x01_00_01, 0x80])
        );
        for big in [true, false] {
            let bytes = |be: &[u8]| -> Vec<u8> {
                let mut b = be.to_vec();
                if !big {
                    b.reverse();
                }
                b
            };
            assert_eq!(
                decode(&bytes(&(-2i16).to_be_bytes()), 1, Encoding::Int16, big),
                Payload::Int(vec![-2])
            );
            assert_eq!(
                decode(&bytes(&(-70_000i32).to_be_bytes()), 1, Encoding::Int32, big),
                Payload::Int(vec![-70_000])
            );
            assert_eq!(
                decode(&bytes(&(-1.5f32).to_be_bytes()), 1, Encoding::Float32, big),
                Payload::Float(vec![-1.5])
            );
            assert_eq!(
                decode(&bytes(&0.1f64.to_be_bytes()), 1, Encoding::Float64, big),
                Payload::Double(vec![0.1])
            );
        }
    }
}
