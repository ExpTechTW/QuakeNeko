//! The error type shared by every decoder and encoder in this crate.

/// Everything that can go wrong while decoding or encoding miniSEED.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MseedError {
    /// The input ends before the record does.
    #[error("truncated input: need {need} bytes, have {have}")]
    Truncated { need: usize, have: usize },
    /// The bytes do not start with a miniSEED 2 or 3 header.
    #[error("not a miniSEED record")]
    NotMiniSeed,
    /// A header field or blockette is inconsistent.
    #[error("invalid header: {0}")]
    InvalidHeader(String),
    /// The data encoding code is unknown or not supported.
    #[error("unsupported data encoding {0}")]
    UnsupportedEncoding(u8),
    /// A record length that is not a supported power of two.
    #[error("invalid record length {0}")]
    InvalidRecordLength(usize),
    /// Steim-compressed data that cannot be decoded.
    #[error("Steim decoding failed: {0}")]
    Steim(String),
    /// A miniSEED 3 record whose CRC-32C does not match its contents.
    #[error("CRC mismatch: stored {stored:#010x}, computed {computed:#010x}")]
    Crc { stored: u32, computed: u32 },
    /// The writer was given something it cannot encode.
    #[error("encoding failed: {0}")]
    Encode(String),
}
