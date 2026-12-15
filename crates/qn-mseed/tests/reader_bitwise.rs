//! Bit snapshot of the decoder: every record of every fixture (`{:?}` of
//! the whole [`Record`], which prints every sample and time exactly), the
//! traces `read_traces` assembles, and the errors of damaged records
//! (a v3 record with a wrong CRC, a v2 header in either byte order, cut
//! short), hashed with FNV-1a and compared with constants recorded before
//! the header checks, the code strings and the CRC were streamlined. The
//! decoder is integer and IEEE parsing only, so the constants hold on any
//! platform. The text goes to `$CARGO_TARGET_TMPDIR/reader_bitwise.txt`.

use std::fmt::Write as _;

use qn_mseed::{decode, read_traces, records};

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

const FIXTURES: [&str; 12] = [
    "anmo_bhz.mseed",
    "anmo_float32_be.mseed",
    "anmo_float64_le.mseed",
    "anmo_int16_be.mseed",
    "anmo_int32_le.mseed",
    "anmo_steim1_be.mseed",
    "anmo_steim2_le.mseed",
    "text_log.mseed",
    "tw_bhz.mseed",
    "tw_bhz_q.mseed",
    "tw_steim2_4096.mseed",
    "v3_mixed.mseed3",
];

fn read(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(p).expect("fixture")
}

#[test]
fn decoding_is_bit_identical_to_the_snapshot() {
    let mut text = String::new();
    for name in FIXTURES {
        let buf = read(name);
        let _ = writeln!(text, "== {name}");
        for r in records(&buf) {
            let _ = writeln!(text, "{r:?}");
        }
        let _ = writeln!(text, "traces {:?}", read_traces(&buf));
        // Damaged copies of the first record.
        let first = decode(&buf);
        let len = first.as_ref().map_or(0, |r| r.record_len);
        if len > 64 {
            let mut bad = buf[..len].to_vec();
            bad[len - 1] ^= 0x5a;
            let _ = writeln!(text, "flipped {:?}", decode(&bad));
            let _ = writeln!(text, "short {:?}", decode(&buf[..len / 2]));
            let mut seq = buf[..len].to_vec();
            seq[..6].copy_from_slice(b" 12 \0 ");
            let _ = writeln!(text, "seq {:?}", decode(&seq));
            let mut codes = buf[..len].to_vec();
            codes[8..13].copy_from_slice(b"\0AB  ");
            codes[13..15].copy_from_slice(b"  ");
            let _ = writeln!(text, "codes {:?}", decode(&codes));
            let mut blank = buf[..len].to_vec();
            blank[..6].copy_from_slice(b"      ");
            let _ = writeln!(text, "blank {:?}", decode(&blank));
        }
    }
    let _ = std::fs::write(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("reader_bitwise.txt"),
        &text,
    );
    assert_eq!(fnv(&text), 0x3274_5fd0_2161_cbd3, "decoded records changed");
}
