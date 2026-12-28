//! miniSEED 2 and 3 decoding, and miniSEED 2 encoding.
//!
//! - [`decode`] reads one record; [`records`] iterates over a buffer of
//!   records of mixed versions and lengths, skipping garbage and padding;
//!   [`read_traces`] merges everything into per-stream [`qn_core::Trace`]s.
//! - miniSEED 2: big- and little-endian headers, blockettes 100, 1000 and
//!   1001, time corrections, encodings TEXT, INT16, INT24, INT32, FLOAT32,
//!   FLOAT64, Steim-1 and Steim-2 (integration constants checked, mismatches
//!   reported as [`DecodeWarning`]s).
//! - miniSEED 3: CRC-32C verified, FDSN source identifiers mapped to
//!   [`qn_core::Nslc`] (see [`sid_to_nslc`]), the same encodings.
//! - [`write_trace`], [`write_traces`], [`encode_int`] and [`write_text`]
//!   produce big-endian miniSEED 2 with blockettes 1000 and 1001.
//!
//! ```
//! use qn_core::{Nslc, Trace};
//! use qn_mseed::{Encoding, read_traces, write_traces};
//!
//! let t = Trace::new(Nslc::new("XX", "DEMO", "", "HHZ"), 1.7e9, 100.0,
//!                    (0..1000).map(|i| (i % 50) as f32).collect());
//! let bytes = write_traces(&[t.clone()], Encoding::Steim2, 512).unwrap();
//! let back = read_traces(&bytes).unwrap();
//! assert_eq!(back, vec![t]);
//! ```

mod bytes;
pub mod crc32c;
mod encoding;
mod error;
mod reader;
mod record;
pub mod steim;
mod v2;
mod v3;
mod writer;

pub use encoding::Encoding;
pub use error::MseedError;
pub use reader::{Records, decode, read_traces, read_traces_packed, records};
pub use record::{DecodeWarning, Header, Payload, Record, V2Header, V3Header};
pub use v3::sid_to_nslc;
pub use writer::{WriteOptions, encode_int, write_text, write_trace, write_traces};
