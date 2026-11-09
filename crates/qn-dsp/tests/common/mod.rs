//! Shared helpers for the parity tests.
#![allow(dead_code)]

use serde_json::Value;

/// The deterministic test signal of `fixtures/gen_scipy.py` (`sig(n)`).
pub fn sig(n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| {
            let f = i as f64;
            (0.05 * f).sin()
                + 0.3 * (0.31 * f + 0.2).cos()
                + if i >= n / 3 { 0.5 } else { 0.0 }
                + 0.1 * (((i * 7919) % 101) as f64 / 50.0 - 1.0)
                + 2.0
        })
        .collect()
}

/// Loads a fixture JSON from `tests/fixtures/`.
pub fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

pub fn f64s(v: &Value) -> Vec<f64> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|x| x.as_f64().expect("number"))
        .collect()
}

pub fn rows(v: &Value) -> Vec<[f64; 6]> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|r| {
            let r = f64s(r);
            [r[0], r[1], r[2], r[3], r[4], r[5]]
        })
        .collect()
}

/// Largest |a − b| relative to max |b| (the reference's scale).
pub fn max_rel_err(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len(), "length mismatch");
    let scale = b
        .iter()
        .fold(0.0f64, |m, v| m.max(v.abs()))
        .max(f64::MIN_POSITIVE);
    a.iter()
        .zip(b)
        .fold(0.0f64, |m, (x, y)| m.max((x - y).abs()))
        / scale
}
