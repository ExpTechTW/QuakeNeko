//! miniSEED 3 (FDSN 2023) decoding.

use crate::bytes::{f64_at, u16_at, u32_at};
use crate::crc32c::crc32c_update;
use crate::v2::{decode_payload, empty_payload};
use crate::{Encoding, Header, MseedError, Record, V3Header};
use qn_core::Nslc;
use qn_core::time::from_year_doy;

/// Fixed header length.
pub(crate) const FIXED_HEADER_LEN: usize = 40;

/// Whether `buf` starts with a plausible miniSEED 3 fixed header.
pub(crate) fn looks_like_v3(buf: &[u8]) -> bool {
    let Some(h) = buf.get(..FIXED_HEADER_LEN) else {
        return false;
    };
    let ns = u32_at(h, 4, false).unwrap_or(u32::MAX);
    let year = u16_at(h, 8, false).unwrap_or(0);
    let doy = u16_at(h, 10, false).unwrap_or(0);
    &h[..3] == b"MS\x03"
        && ns < 1_000_000_000
        && (1800..=2500).contains(&year)
        && (1..=366).contains(&doy)
        && h[12] <= 23
        && h[13] <= 59
        && h[14] <= 60
}

/// Total record length from the header's three length fields.
pub(crate) fn record_length(buf: &[u8]) -> Option<usize> {
    let id = *buf.get(33)? as usize;
    let extra = u16_at(buf, 34, false)? as usize;
    let data = u32_at(buf, 36, false)? as usize;
    FIXED_HEADER_LEN
        .checked_add(id)?
        .checked_add(extra)?
        .checked_add(data)
}

/// Converts an FDSN source identifier (`FDSN:NET_STA_LOC_B_S_SS`) to an
/// [`Nslc`]. Single-character band/source/subsource codes are joined into a
/// SEED channel (`BHZ`); other channel codes keep their underscores.
pub fn sid_to_nslc(sid: &str) -> Result<Nslc, MseedError> {
    let bad = || MseedError::InvalidHeader(format!("invalid source identifier {sid:?}"));
    let body = sid.strip_prefix("FDSN:").ok_or_else(bad)?;
    let mut parts = body.splitn(4, '_');
    let (Some(net), Some(sta), Some(loc), Some(chan)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    if net.is_empty() || sta.is_empty() || chan.is_empty() {
        return Err(bad());
    }
    let cp: Vec<&str> = chan.split('_').collect();
    let cha = if cp.len() == 3 && cp.iter().all(|p| p.chars().count() == 1) {
        cp.concat()
    } else {
        chan.to_string()
    };
    Ok(Nslc::new(net, sta, loc, &cha))
}

/// The bytes of a whole record that name the stream.
pub(crate) fn sid_bytes(rec: &[u8]) -> &[u8] {
    &rec[FIXED_HEADER_LEN..FIXED_HEADER_LEN + rec[33] as usize]
}

/// The source identifier in [`sid_bytes`].
pub(crate) fn sid_text(sid: &[u8]) -> String {
    String::from_utf8_lossy(sid)
        .trim_end_matches('\0')
        .to_string()
}

/// Decodes the miniSEED 3 record at the start of `buf`, verifying its CRC.
pub(crate) fn decode_v3(buf: &[u8]) -> Result<Record, MseedError> {
    if buf.len() < FIXED_HEADER_LEN {
        return Err(MseedError::Truncated {
            need: FIXED_HEADER_LEN,
            have: buf.len(),
        });
    }
    if !looks_like_v3(buf) {
        return Err(MseedError::NotMiniSeed);
    }
    let len = record_length(buf).ok_or(MseedError::NotMiniSeed)?;
    if len > buf.len() {
        return Err(MseedError::Truncated {
            need: len,
            have: buf.len(),
        });
    }
    let rec = &buf[..len];
    let stored = u32_at(rec, 28, false).unwrap_or(0);
    // The CRC of the record with its CRC field zeroed.
    let computed = !crc32c_update(
        crc32c_update(crc32c_update(!0, &rec[..28]), &[0; 4]),
        &rec[32..],
    );
    if stored != computed {
        return Err(MseedError::Crc { stored, computed });
    }

    let ns = u32_at(rec, 4, false).unwrap_or(0);
    let year = u16_at(rec, 8, false).unwrap_or(0) as i32;
    let doy = u16_at(rec, 10, false).unwrap_or(0) as u32;
    let start =
        from_year_doy(year, doy, rec[12] as u32, rec[13] as u32, rec[14] as f64) + ns as f64 * 1e-9;
    let enc_code = rec[15];
    let raw_rate = f64_at(rec, 16, false).unwrap_or(0.0);
    if !raw_rate.is_finite() {
        return Err(MseedError::InvalidHeader(format!("sample rate {raw_rate}")));
    }
    let rate = if raw_rate < 0.0 {
        -1.0 / raw_rate
    } else {
        raw_rate
    };
    let count = u32_at(rec, 24, false).unwrap_or(0) as usize;
    let id_len = rec[33] as usize;
    let extra_len = u16_at(rec, 34, false).unwrap_or(0) as usize;
    let id_end = FIXED_HEADER_LEN + id_len;
    let extra_end = id_end + extra_len;
    let sid = sid_text(sid_bytes(rec));
    let nslc = sid_to_nslc(&sid)?;
    let extra_headers = String::from_utf8_lossy(&rec[id_end..extra_end]).into_owned();
    let encoding =
        Encoding::from_code(enc_code).ok_or(MseedError::UnsupportedEncoding(enc_code))?;
    let data = &rec[extra_end..];
    let mut warnings = Vec::new();
    let payload = if count == 0 {
        empty_payload(encoding)
    } else {
        // Primitive encodings are little-endian; Steim frames are big-endian.
        decode_payload(data, encoding, count, encoding.is_steim(), &mut warnings)?
    };

    Ok(Record {
        nslc,
        start,
        rate,
        seq: None,
        encoding,
        record_len: len,
        sample_count: count,
        payload,
        header: Header::V3(V3Header {
            flags: rec[3],
            publication_version: rec[32],
            sid,
            extra_headers,
            crc: stored,
        }),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sid_parsing() {
        assert_eq!(
            sid_to_nslc("FDSN:IU_ANMO_00_B_H_Z").unwrap(),
            Nslc::new("IU", "ANMO", "00", "BHZ")
        );
        assert_eq!(
            sid_to_nslc("FDSN:TW_NACB__B_H_Z").unwrap(),
            Nslc::new("TW", "NACB", "", "BHZ")
        );
        assert_eq!(sid_to_nslc("FDSN:XX_EXT__B_H_ZZ").unwrap().cha, "B_H_ZZ");
        assert_eq!(sid_to_nslc("FDSN:XX_EXT__BHZ").unwrap().cha, "BHZ");
        for bad in [
            "IU_ANMO_00_B_H_Z",
            "FDSN:IU_ANMO_00",
            "FDSN:_ANMO_00_B_H_Z",
            "FDSN:IU__00_B_H_Z",
            "FDSN:IU_ANMO_00_",
            "",
        ] {
            assert!(
                matches!(sid_to_nslc(bad), Err(MseedError::InvalidHeader(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn header_checks() {
        let mut h = [0u8; 40];
        h[..3].copy_from_slice(b"MS\x03");
        h[8..10].copy_from_slice(&2024u16.to_le_bytes());
        h[10..12].copy_from_slice(&93u16.to_le_bytes());
        assert!(looks_like_v3(&h));
        assert_eq!(record_length(&h), Some(40));
        h[33] = 21;
        h[34..36].copy_from_slice(&5u16.to_le_bytes());
        h[36..40].copy_from_slice(&100u32.to_le_bytes());
        assert_eq!(record_length(&h), Some(166));
        h[2] = 2;
        assert!(!looks_like_v3(&h));
        h[2] = 3;
        h[4..8].copy_from_slice(&1_000_000_000u32.to_le_bytes());
        assert!(!looks_like_v3(&h));
        assert!(!looks_like_v3(&h[..39]));
        assert_eq!(record_length(&h[..35]), None);
    }
}
