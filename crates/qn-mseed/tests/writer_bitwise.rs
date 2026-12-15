//! Byte-level pin of the Steim writers. The hashes were captured from the
//! writer as it was before the per-record Steim chunk was capped to what one
//! record can hold (it used to difference 65 535 samples per record); any
//! change in the bytes written is a behaviour change.

mod common;

use common::Rng;
use qn_core::{Nslc, Trace};
use qn_mseed::{Encoding, WriteOptions, encode_int, write_trace, write_traces};

const T0: f64 = 1_712_102_289.123_456;

fn nslc() -> Nslc {
    Nslc::new("TW", "NACB", "", "HHZ")
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A random walk whose step size changes every few hundred samples so every
/// Steim packing (4..32-bit differences) and record boundary shows up.
fn series(n: usize, seed: u64) -> Vec<i32> {
    let mut rng = Rng(seed);
    let mut x = 0i64;
    let mut amp = 1i64;
    (0..n)
        .map(|i| {
            if i % 337 == 0 {
                amp = [1, 7, 15, 31, 127, 511, 16_383, 1 << 20, 1 << 28][rng.below(9)];
            }
            x += (rng.next() % (2 * amp as u64 + 1)) as i64 - amp;
            x = x.clamp(-(1 << 29), 1 << 29);
            x as i32
        })
        .collect()
}

fn opts(encoding: Encoding, record_len: usize) -> WriteOptions {
    WriteOptions {
        encoding,
        record_len,
        ..WriteOptions::default()
    }
}

#[test]
fn steim_integer_series_bytes_are_pinned() {
    let x = series(70_001, 0x5eed);
    let mut got = Vec::new();
    for enc in [Encoding::Steim1, Encoding::Steim2] {
        for len in [128, 512, 4096] {
            let b = encode_int(&nslc(), T0, 100.0, &x, &opts(enc, len)).unwrap();
            got.push((enc, len, b.len(), fnv1a(&b)));
        }
    }
    let want = [
        (332_672, 10_993_602_033_198_805_513),
        (167_936, 17_152_160_085_030_100_029),
        (147_456, 12_077_392_578_613_900_314),
        (292_224, 17_517_288_597_302_651_870),
        (147_968, 13_697_535_434_198_092_308),
        (131_072, 8_823_630_061_878_884_765),
    ];
    let got: Vec<(usize, u64)> = got.iter().map(|g| (g.2, g.3)).collect();
    assert_eq!(got, want, "Steim1 then Steim2, record_len 128/512/4096");
}

#[test]
fn steim_float_trace_with_gaps_bytes_are_pinned() {
    let mut data: Vec<f32> = series(90_000, 77).iter().map(|&v| v as f32 * 0.5).collect();
    for i in [5, 20_000, 20_001, 65_534, 65_535, 65_536, 80_000] {
        data[i] = f32::NAN;
    }
    let tr = Trace::new(nslc(), T0, 100.0, data);
    let mut got = Vec::new();
    for enc in [Encoding::Steim1, Encoding::Steim2] {
        let b = write_trace(&tr, &opts(enc, 512)).unwrap();
        got.push((b.len(), fnv1a(&b)));
        let b = write_traces(std::slice::from_ref(&tr), enc, 4096).unwrap();
        got.push((b.len(), fnv1a(&b)));
    }
    let want = [
        (214_528, 2_712_307_532_035_936_297),
        (200_704, 9_362_311_998_307_725_821),
        (191_488, 4_518_569_291_579_269_829),
        (180_224, 9_003_770_536_317_941_764),
    ];
    assert_eq!(got, want);
}

/// Timing of one hour of 100 Hz data through the Steim-2 writer (min of 7).
/// `cargo test --release -p qn-mseed --test writer_bitwise -- --ignored --nocapture`
#[test]
#[ignore = "timing only"]
fn time_write_one_hour_steim2() {
    let data: Vec<f32> = series(360_000, 3).iter().map(|&v| v as f32).collect();
    let tr = Trace::new(nslc(), T0, 100.0, data);
    let mut best = f64::INFINITY;
    for _ in 0..7 {
        let t = std::time::Instant::now();
        let b = write_traces(std::slice::from_ref(&tr), Encoding::Steim2, 512).unwrap();
        best = best.min(t.elapsed().as_secs_f64());
        std::hint::black_box(b);
    }
    println!("write_traces 1 h Steim-2/512: {:.3} ms", best * 1e3);
}
