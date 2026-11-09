//! Decoded records: samples plus the header fields callers care about.

use crate::Encoding;
use qn_core::{Epoch, Nslc, Trace};

/// Decoded samples, in the type the encoding stores.
#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    /// INT16, INT24, INT32, Steim-1 and Steim-2.
    Int(Vec<i32>),
    /// FLOAT32.
    Float(Vec<f32>),
    /// FLOAT64.
    Double(Vec<f64>),
    /// ASCII text, exactly the record's sample count of bytes (lossy UTF-8,
    /// not trimmed: SeedLink splits XML across records at arbitrary bytes).
    Text(String),
}

impl Payload {
    /// Number of samples (bytes for text).
    pub fn len(&self) -> usize {
        match self {
            Self::Int(v) => v.len(),
            Self::Float(v) => v.len(),
            Self::Double(v) => v.len(),
            Self::Text(s) => s.len(),
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The samples as `f32` (integers above 2^24 lose precision); `None` for text.
    pub fn to_f32(&self) -> Option<Vec<f32>> {
        match self {
            Self::Int(v) => Some(v.iter().map(|&x| x as f32).collect()),
            Self::Float(v) => Some(v.clone()),
            Self::Double(v) => Some(v.iter().map(|&x| x as f32).collect()),
            Self::Text(_) => None,
        }
    }

    /// The text of a text record.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }
}

/// A non-fatal problem found while decoding a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeWarning {
    /// The last decoded Steim sample differs from the reverse integration
    /// constant Xn stored in the first frame.
    IntegrationConstantMismatch { expected: i32, actual: i32 },
    /// Fewer Steim differences than the header's sample count; only the
    /// decodable samples are returned.
    SampleCountMismatch { header: usize, decoded: usize },
}

/// miniSEED 2 header details beyond the common [`Record`] fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct V2Header {
    /// Data quality indicator: `D`, `R`, `Q` or `M`.
    pub quality: char,
    /// Activity flags (byte 36). Bit 1 (0x02): time correction already applied.
    pub activity_flags: u8,
    /// I/O and clock flags (byte 37).
    pub io_flags: u8,
    /// Data quality flags (byte 38).
    pub quality_flags: u8,
    /// Time correction field, units of 0.0001 s.
    pub time_correction: i32,
    /// Whether this decoder added `time_correction` to [`Record::start`].
    pub correction_applied: bool,
    /// Blockette 1001 timing quality, percent.
    pub timing_quality: Option<u8>,
    /// Blockette 1001 microsecond offset (already added to the start time).
    pub microseconds: i8,
    /// Header byte order.
    pub big_endian: bool,
    /// Data byte order (blockette 1000 word order; header order without it).
    pub data_big_endian: bool,
    /// The blockette types found, in chain order.
    pub blockettes: Vec<u16>,
}

/// miniSEED 3 header details beyond the common [`Record`] fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct V3Header {
    /// Record flags (bit 0 calibration, bit 1 time questionable, bit 2 clock locked).
    pub flags: u8,
    /// Data publication version.
    pub publication_version: u8,
    /// FDSN source identifier, e.g. `FDSN:IU_ANMO_00_B_H_Z`.
    pub sid: String,
    /// Extra headers (JSON text, empty when absent).
    pub extra_headers: String,
    /// The stored (and verified) CRC-32C.
    pub crc: u32,
}

/// Format-specific header fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Header {
    /// miniSEED 2.
    V2(V2Header),
    /// miniSEED 3.
    V3(V3Header),
}

/// One decoded miniSEED record.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// Stream identifier (from the v2 header codes or the v3 source id).
    pub nslc: Nslc,
    /// Time of the first sample, with blockette 1001 microseconds and any
    /// pending time correction applied.
    pub start: Epoch,
    /// Samples per second (0 for text/log records).
    pub rate: f64,
    /// miniSEED 2 sequence number (`None` for v3 or a non-numeric field).
    pub seq: Option<u32>,
    /// Data encoding of the payload.
    pub encoding: Encoding,
    /// Bytes the record occupies in its buffer.
    pub record_len: usize,
    /// Sample count stated in the header.
    pub sample_count: usize,
    /// The decoded samples.
    pub payload: Payload,
    /// Format-specific header fields.
    pub header: Header,
    /// Non-fatal problems found while decoding.
    pub warnings: Vec<DecodeWarning>,
}

impl Record {
    /// The samples as a [`Trace`]; `None` for text records, empty records or
    /// a non-positive sample rate.
    pub fn to_trace(&self) -> Option<Trace> {
        let timed = self.rate > 0.0 && self.rate.is_finite();
        if !timed {
            return None;
        }
        let data = self.payload.to_f32()?;
        if data.is_empty() {
            return None;
        }
        Some(Trace::new(self.nslc.clone(), self.start, self.rate, data))
    }

    /// Time of the last sample (`start` for empty or rate-less records).
    pub fn end(&self) -> Epoch {
        let n = self.payload.len();
        let timed = self.rate > 0.0 && self.rate.is_finite();
        if n == 0 || !timed || matches!(self.payload, Payload::Text(_)) {
            self.start
        } else {
            self.start + (n - 1) as f64 / self.rate
        }
    }

    /// Whether this record carries waveform samples (not text).
    pub fn is_data(&self) -> bool {
        !matches!(self.payload, Payload::Text(_))
    }

    /// The miniSEED format version, 2 or 3.
    pub fn version(&self) -> u8 {
        match self.header {
            Header::V2(_) => 2,
            Header::V3(_) => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(payload: Payload, rate: f64) -> Record {
        Record {
            nslc: Nslc::new("XX", "TEST", "", "HHZ"),
            start: 100.0,
            rate,
            seq: Some(1),
            encoding: Encoding::Int32,
            record_len: 512,
            sample_count: payload.len(),
            payload,
            header: Header::V2(V2Header::default()),
            warnings: vec![],
        }
    }

    #[test]
    fn payload_conversions() {
        let p = Payload::Int(vec![1, -2, 16_777_217]);
        assert_eq!(p.len(), 3);
        assert!(!p.is_empty());
        assert_eq!(p.to_f32(), Some(vec![1.0, -2.0, 16_777_216.0]));
        assert_eq!(Payload::Float(vec![0.5]).to_f32(), Some(vec![0.5]));
        assert_eq!(
            Payload::Double(vec![0.25, 1e300]).to_f32(),
            Some(vec![0.25, f32::INFINITY])
        );
        let t = Payload::Text("abc".into());
        assert_eq!(t.to_f32(), None);
        assert_eq!(t.as_text(), Some("abc"));
        assert_eq!(p.as_text(), None);
        assert!(Payload::Int(vec![]).is_empty());
    }

    #[test]
    fn to_trace_and_end() {
        let r = rec(Payload::Int(vec![1, 2, 3, 4, 5]), 2.0);
        let t = r.to_trace().unwrap();
        assert_eq!(t.start, 100.0);
        assert_eq!(t.rate, 2.0);
        assert_eq!(t.data, vec![1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(r.end(), 102.0);
        assert!(r.is_data());
        assert_eq!(r.version(), 2);

        assert!(rec(Payload::Int(vec![1]), 0.0).to_trace().is_none());
        assert!(rec(Payload::Int(vec![1]), f64::NAN).to_trace().is_none());
        assert!(
            rec(Payload::Int(vec![1]), f64::INFINITY)
                .to_trace()
                .is_none()
        );
        assert!(rec(Payload::Int(vec![]), 1.0).to_trace().is_none());
        let txt = rec(Payload::Text("log".into()), 0.0);
        assert!(txt.to_trace().is_none());
        assert!(!txt.is_data());
        assert_eq!(txt.end(), 100.0);
        assert_eq!(rec(Payload::Int(vec![]), 1.0).end(), 100.0);
        let mut v3 = rec(Payload::Int(vec![1]), 1.0);
        v3.header = Header::V3(V3Header::default());
        assert_eq!(v3.version(), 3);
    }
}
