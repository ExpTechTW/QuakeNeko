//! Fixture loading shared by the integration tests.
#![allow(dead_code)]

use std::path::PathBuf;

pub fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Expected samples of one record, as the reference decoder printed them.
#[derive(Clone, Debug, PartialEq)]
pub enum Samples {
    Int(Vec<i64>),
    Float(Vec<f64>),
    Text(Vec<u8>),
}

/// One record as decoded by ObsPy (v2) or pymseed (v3).
#[derive(Clone, Debug)]
pub struct Expected {
    pub fields: Vec<String>,
    pub samples: Samples,
}

impl Expected {
    pub fn field(&self, i: usize) -> &str {
        &self.fields[i]
    }
}

/// Parses an `*.expected.txt` file: `R ...` header lines each followed by an
/// `S ...` sample line (integers, floats, or hex text when `encoding == 0`).
pub fn expected(name: &str, encoding_field: usize) -> Vec<Expected> {
    let text = String::from_utf8(fixture(name)).unwrap();
    let mut out = Vec::new();
    let mut lines = text.lines().filter(|l| !l.starts_with('#'));
    while let Some(r) = lines.next() {
        let fields: Vec<String> = r.split_whitespace().skip(1).map(String::from).collect();
        let s = lines.next().expect("S line");
        let body = s.strip_prefix("S").unwrap().trim();
        let samples = if fields[encoding_field] == "0" {
            Samples::Text(
                (0..body.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&body[i..i + 2], 16).unwrap())
                    .collect(),
            )
        } else if body.contains('.') || body.contains('e') {
            Samples::Float(
                body.split_whitespace()
                    .map(|v| v.parse().unwrap())
                    .collect(),
            )
        } else {
            Samples::Int(
                body.split_whitespace()
                    .map(|v| v.parse().unwrap())
                    .collect(),
            )
        };
        out.push(Expected { fields, samples });
    }
    out
}

/// Epoch seconds rounded to integer microseconds.
pub fn us(t: f64) -> i64 {
    (t * 1e6).round() as i64
}

/// Deterministic xorshift64* generator for fuzz-style tests.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}
