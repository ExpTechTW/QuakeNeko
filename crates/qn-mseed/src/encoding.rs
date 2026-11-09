//! SEED data encoding formats (blockette 1000 / miniSEED 3 header byte 15).

use std::fmt;

/// A miniSEED data encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// 0: ASCII text (log records, SeedLink INFO responses).
    Text,
    /// 1: 16-bit integers.
    Int16,
    /// 2: 24-bit integers.
    Int24,
    /// 3: 32-bit integers.
    Int32,
    /// 4: IEEE 32-bit floats.
    Float32,
    /// 5: IEEE 64-bit floats.
    Float64,
    /// 10: Steim-1 compressed integers.
    Steim1,
    /// 11: Steim-2 compressed integers.
    Steim2,
}

impl Encoding {
    /// The encoding for a SEED code, or `None` if this crate cannot decode it.
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Text,
            1 => Self::Int16,
            2 => Self::Int24,
            3 => Self::Int32,
            4 => Self::Float32,
            5 => Self::Float64,
            10 => Self::Steim1,
            11 => Self::Steim2,
            _ => return None,
        })
    }

    /// The SEED code of this encoding.
    pub fn code(self) -> u8 {
        match self {
            Self::Text => 0,
            Self::Int16 => 1,
            Self::Int24 => 2,
            Self::Int32 => 3,
            Self::Float32 => 4,
            Self::Float64 => 5,
            Self::Steim1 => 10,
            Self::Steim2 => 11,
        }
    }

    /// Bytes per sample for fixed-width encodings; `None` for Steim.
    pub fn sample_size(self) -> Option<usize> {
        match self {
            Self::Text => Some(1),
            Self::Int16 => Some(2),
            Self::Int24 => Some(3),
            Self::Int32 | Self::Float32 => Some(4),
            Self::Float64 => Some(8),
            Self::Steim1 | Self::Steim2 => None,
        }
    }

    /// Whether this is Steim-1 or Steim-2.
    pub fn is_steim(self) -> bool {
        matches!(self, Self::Steim1 | Self::Steim2)
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text => "TEXT",
            Self::Int16 => "INT16",
            Self::Int24 => "INT24",
            Self::Int32 => "INT32",
            Self::Float32 => "FLOAT32",
            Self::Float64 => "FLOAT64",
            Self::Steim1 => "STEIM1",
            Self::Steim2 => "STEIM2",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Encoding; 8] = [
        Encoding::Text,
        Encoding::Int16,
        Encoding::Int24,
        Encoding::Int32,
        Encoding::Float32,
        Encoding::Float64,
        Encoding::Steim1,
        Encoding::Steim2,
    ];

    #[test]
    fn codes_round_trip() {
        for e in ALL {
            assert_eq!(Encoding::from_code(e.code()), Some(e));
        }
        let codes: Vec<u8> = ALL.iter().map(|e| e.code()).collect();
        assert_eq!(codes, vec![0, 1, 2, 3, 4, 5, 10, 11]);
        for c in [6, 7, 8, 9, 12, 13, 14, 15, 16, 19, 30, 255] {
            assert_eq!(Encoding::from_code(c), None, "code {c}");
        }
    }

    #[test]
    fn sizes_and_names() {
        let sizes: Vec<Option<usize>> = ALL.iter().map(|e| e.sample_size()).collect();
        assert_eq!(
            sizes,
            vec![
                Some(1),
                Some(2),
                Some(3),
                Some(4),
                Some(4),
                Some(8),
                None,
                None
            ]
        );
        assert!(Encoding::Steim1.is_steim() && Encoding::Steim2.is_steim());
        assert!(!Encoding::Int32.is_steim());
        let names: Vec<String> = ALL.iter().map(|e| e.to_string()).collect();
        assert_eq!(
            names.join(","),
            "TEXT,INT16,INT24,INT32,FLOAT32,FLOAT64,STEIM1,STEIM2"
        );
    }
}
