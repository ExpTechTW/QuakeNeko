//! Hand-crafted header cases and malformed input: every branch of the
//! header/blockette logic, plus fuzz-style truncation and mutation that must
//! never panic.

mod common;

use common::{Rng, fixture, us};
use qn_core::Nslc;
use qn_core::{Trace, TraceBuffer};
use qn_mseed::{
    DecodeWarning, Encoding, Header, MseedError, Payload, WriteOptions, decode, encode_int,
    read_traces, read_traces_packed, records,
};
use std::collections::BTreeMap;

fn nslc() -> Nslc {
    Nslc::new("XX", "TEST", "00", "HHZ")
}

const T0: f64 = 1_712_102_289.5; // 2024-04-02T23:58:09.5Z

/// One 512-byte big-endian record from our writer.
fn base(encoding: Encoding, samples: &[i32]) -> Vec<u8> {
    let opts = WriteOptions {
        encoding,
        ..WriteOptions::default()
    };
    encode_int(&nslc(), T0, 100.0, samples, &opts).unwrap()
}

fn v2(r: &qn_mseed::Record) -> &qn_mseed::V2Header {
    match &r.header {
        Header::V2(h) => h,
        Header::V3(_) => panic!("v3"),
    }
}

#[test]
fn time_correction_applied_unless_flagged() {
    let mut rec = base(Encoding::Int32, &[1, 2, 3]);
    rec[40..44].copy_from_slice(&12_345i32.to_be_bytes()); // +1.2345 s
    let r = decode(&rec).unwrap();
    assert_eq!(us(r.start), us(T0) + 1_234_500);
    assert!(v2(&r).correction_applied);
    assert_eq!(v2(&r).time_correction, 12_345);
    rec[36] = 0x02; // already applied
    let r = decode(&rec).unwrap();
    assert_eq!(us(r.start), us(T0));
    assert!(!v2(&r).correction_applied);
    assert_eq!(v2(&r).activity_flags, 0x02);
    rec[40..44].copy_from_slice(&(-5_000i32).to_be_bytes());
    rec[36] = 0;
    assert_eq!(us(decode(&rec).unwrap().start), us(T0) - 500_000);
}

#[test]
fn blockette_1001_microseconds() {
    let t = T0 + 0.000_037;
    let rec = encode_int(&nslc(), t, 100.0, &[5, 6], &WriteOptions::default()).unwrap();
    let r = decode(&rec).unwrap();
    assert_eq!(us(r.start), us(t));
    assert_eq!(v2(&r).microseconds, 37);
    // Negative offsets (SEED allows −50..+49) subtract.
    let mut rec = rec;
    rec[61] = (-20i8) as u8;
    assert_eq!(us(decode(&rec).unwrap().start), us(T0) - 20);
}

#[test]
fn sequence_number_forms() {
    let mut rec = base(Encoding::Int32, &[1]);
    for (field, want) in [
        (b"000042", Some(42)),
        (b"   123", Some(123)),
        (b"123   ", Some(123)),
        (b"      ", None),
        (b"\0\0\0\0\0\0", None),
        (b"12 3  ", None),
    ] {
        rec[..6].copy_from_slice(field);
        assert_eq!(
            decode(&rec).unwrap().seq,
            want,
            "{:?}",
            String::from_utf8_lossy(field)
        );
    }
}

#[test]
fn record_without_blockette_1000_uses_steim1_and_probes_length() {
    let samples: Vec<i32> = (0..60).map(|i| i * i).collect();
    let mut one = base(Encoding::Steim1, &samples);
    // Drop B1000: chain starts at B1001 (offset 56), one blockette.
    one[46..48].copy_from_slice(&56u16.to_be_bytes());
    one[39] = 1;
    let mut buf = one.clone();
    buf.extend_from_slice(&one);
    buf.extend_from_slice(&base(Encoding::Int32, &[7, 8, 9]));
    let recs: Vec<_> = records(&buf).map(Result::unwrap).collect();
    assert_eq!(recs.len(), 3);
    assert_eq!(recs[0].record_len, 512);
    assert_eq!(recs[0].encoding, Encoding::Steim1);
    assert_eq!(recs[0].payload, Payload::Int(samples.clone()));
    assert_eq!(v2(&recs[0]).blockettes, vec![1001]);
    assert_eq!(recs[2].payload, Payload::Int(vec![7, 8, 9]));
    // decode() alone finds the next header too; a lone record spans the buffer.
    assert_eq!(decode(&buf).unwrap().record_len, 512);
    assert_eq!(decode(&one).unwrap().record_len, 512);
}

#[test]
fn integration_constant_mismatch_is_reported_not_fatal() {
    let samples: Vec<i32> = (0..40).map(|i| 100 - i * 3).collect();
    let mut rec = base(Encoding::Steim2, &samples);
    rec[64 + 8..64 + 12].copy_from_slice(&12_345i32.to_be_bytes());
    let r = decode(&rec).unwrap();
    assert_eq!(r.payload, Payload::Int(samples));
    assert_eq!(
        r.warnings,
        vec![DecodeWarning::IntegrationConstantMismatch {
            expected: 12_345,
            actual: -17
        }]
    );
}

#[test]
fn header_errors() {
    let good = base(Encoding::Int32, &[1, 2, 3, 4]);
    // Unknown encoding.
    let mut r = good.clone();
    r[52] = 19;
    assert_eq!(decode(&r), Err(MseedError::UnsupportedEncoding(19)));
    // Record length exponents outside 7..=16.
    for exp in [6u8, 17, 40, 255] {
        let mut r = good.clone();
        r[54] = exp;
        assert!(
            matches!(decode(&r), Err(MseedError::InvalidRecordLength(_))),
            "exp {exp}"
        );
    }
    // Blockette chain pointing backwards.
    let mut r = good.clone();
    r[58..60].copy_from_slice(&48u16.to_be_bytes());
    assert!(matches!(decode(&r), Err(MseedError::InvalidHeader(_))));
    // First blockette inside the fixed header.
    let mut r = good.clone();
    r[46..48].copy_from_slice(&20u16.to_be_bytes());
    assert!(matches!(decode(&r), Err(MseedError::InvalidHeader(_))));
    // First blockette beyond the buffer.
    let mut r = good.clone();
    r[46..48].copy_from_slice(&600u16.to_be_bytes());
    assert!(matches!(decode(&r), Err(MseedError::Truncated { .. })));
    // Blockette 1000 cut off by the end of the buffer.
    assert!(matches!(
        decode(&good[..52]),
        Err(MseedError::Truncated { .. })
    ));
    // Data offset beyond the record / inside the fixed header.
    for off in [600u16, 0, 47] {
        let mut r = good.clone();
        r[44..46].copy_from_slice(&off.to_be_bytes());
        assert!(
            matches!(decode(&r), Err(MseedError::InvalidHeader(_))),
            "offset {off}"
        );
    }
    // More samples than the data section holds.
    let mut r = good.clone();
    r[30..32].copy_from_slice(&200u16.to_be_bytes());
    assert_eq!(
        decode(&r),
        Err(MseedError::Truncated {
            need: 800,
            have: 448
        })
    );
    // Record longer than the buffer.
    assert_eq!(
        decode(&good[..300]),
        Err(MseedError::Truncated {
            need: 512,
            have: 300
        })
    );
    // Not miniSEED at all.
    assert_eq!(decode(&[0u8; 100]), Err(MseedError::NotMiniSeed));
    assert_eq!(
        decode(b"short"),
        Err(MseedError::Truncated { need: 48, have: 5 })
    );
    assert_eq!(
        decode(b"MS\x03 not really a record but long enough......"),
        Err(MseedError::NotMiniSeed)
    );
    // Zero samples decode to an empty payload of the right kind.
    let mut r = good.clone();
    r[30..32].copy_from_slice(&0u16.to_be_bytes());
    r[44..46].copy_from_slice(&0u16.to_be_bytes());
    let d = decode(&r).unwrap();
    assert_eq!(d.payload, Payload::Int(vec![]));
    assert!(d.to_trace().is_none());
}

#[test]
fn unknown_blockettes_are_skipped_and_listed() {
    let mut r = base(Encoding::Int32, &[1, 2, 3]);
    // Turn B1001 into an unknown blockette type 2000-ish (keep its length).
    r[56..58].copy_from_slice(&500u16.to_be_bytes());
    let d = decode(&r).unwrap();
    assert_eq!(v2(&d).blockettes, vec![1000, 500]);
    assert_eq!(v2(&d).timing_quality, None);
    assert_eq!(d.payload, Payload::Int(vec![1, 2, 3]));
}

#[test]
fn records_skip_garbage_padding_and_continue_after_errors() {
    let a = base(Encoding::Int32, &[1, 2, 3]);
    let b = base(Encoding::Steim2, &[4, 5, 6]);
    let mut bad = base(Encoding::Int16, &[9]);
    bad[52] = 19; // unsupported encoding: valid header, undecodable body
    let mut buf = b"some leading junk \xff\xfe".to_vec();
    buf.extend_from_slice(&a);
    buf.extend_from_slice(&[0u8; 333]);
    buf.extend_from_slice(&bad);
    buf.extend_from_slice(
        b"000000X garbage that nearly looks like a header ......................",
    );
    buf.extend_from_slice(&b);
    buf.extend_from_slice(&[0u8; 64]);
    let out: Vec<_> = records(&buf).collect();
    assert_eq!(out.len(), 3);
    assert_eq!(
        out[0].as_ref().unwrap().payload,
        Payload::Int(vec![1, 2, 3])
    );
    assert_eq!(out[1], Err(MseedError::UnsupportedEncoding(19)));
    assert_eq!(
        out[2].as_ref().unwrap().payload,
        Payload::Int(vec![4, 5, 6])
    );
    // read_traces keeps the good ones.
    let t = read_traces(&buf).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].len(), 3, "the two records overlap in time; first wins");
}

#[test]
fn truncated_tail_yields_one_error_then_ends() {
    let a = base(Encoding::Int32, &[1, 2, 3]);
    let mut buf = a.clone();
    buf.extend_from_slice(&a[..200]);
    let mut it = records(&buf);
    assert!(it.next().unwrap().is_ok());
    assert_eq!(it.position(), 512);
    assert_eq!(
        it.next(),
        Some(Err(MseedError::Truncated {
            need: 512,
            have: 200
        }))
    );
    assert_eq!(it.next(), None);
    // A tail too short for a header but starting like one.
    let mut buf = a.clone();
    buf.extend_from_slice(&a[..20]);
    let out: Vec<_> = records(&buf).collect();
    assert_eq!(out.len(), 2);
    assert!(matches!(
        out[1],
        Err(MseedError::Truncated { have: 20, .. })
    ));
    // Truncated miniSEED 3.
    let v3 = fixture("v3_mixed.mseed3");
    let out: Vec<_> = records(&v3[..150]).collect();
    assert_eq!(
        out,
        vec![Err(MseedError::Truncated {
            need: 189,
            have: 150
        })]
    );
    let out: Vec<_> = records(&v3[..30]).collect();
    assert!(matches!(out[..], [Err(MseedError::Truncated { .. })]));
}

#[test]
fn broken_blockette_chain_resynchronises() {
    let mut bad = base(Encoding::Int32, &[1]);
    bad[46..48].copy_from_slice(&700u16.to_be_bytes());
    let good = base(Encoding::Int32, &[2]);
    let mut buf = bad;
    buf.extend_from_slice(&good);
    let out: Vec<_> = records(&buf).collect();
    assert!(matches!(out[0], Err(MseedError::Truncated { .. })));
    assert_eq!(
        out.last().unwrap().as_ref().unwrap().payload,
        Payload::Int(vec![2])
    );
}

#[test]
fn v3_errors() {
    let v3 = fixture("v3_mixed.mseed3");
    let first = &v3[..189];
    assert!(decode(first).is_ok());
    // CRC detects a flipped data byte.
    let mut r = first.to_vec();
    r[150] ^= 0x40;
    assert!(matches!(decode(&r), Err(MseedError::Crc { .. })));
    // The iterator reports it and continues.
    let mut buf = r.clone();
    buf.extend_from_slice(&v3[189..]);
    let out: Vec<_> = records(&buf).collect();
    assert!(matches!(out[0], Err(MseedError::Crc { .. })));
    assert!(out[1..].iter().all(Result::is_ok));
    // Header fields that are checked after the CRC.
    let fix_crc = |r: &mut Vec<u8>| {
        r[28..32].fill(0);
        let c = qn_mseed::crc32c::crc32c(r);
        r[28..32].copy_from_slice(&c.to_le_bytes());
    };
    let mut r = first.to_vec();
    r[16..24].copy_from_slice(&f64::NAN.to_le_bytes());
    fix_crc(&mut r);
    assert!(matches!(decode(&r), Err(MseedError::InvalidHeader(_))));
    let mut r = first.to_vec();
    r[40..45].copy_from_slice(b"XDSN:");
    fix_crc(&mut r);
    assert!(matches!(decode(&r), Err(MseedError::InvalidHeader(_))));
    let mut r = first.to_vec();
    r[15] = 99;
    fix_crc(&mut r);
    assert_eq!(decode(&r), Err(MseedError::UnsupportedEncoding(99)));
    // Flags and publication version are reported.
    let mut r = first.to_vec();
    r[3] = 0b110;
    r[32] = 4;
    fix_crc(&mut r);
    let Header::V3(h) = decode(&r).unwrap().header else {
        panic!()
    };
    assert_eq!((h.flags, h.publication_version), (0b110, 4));
}

#[test]
fn read_traces_error_cases() {
    assert_eq!(read_traces(&[]), Ok(vec![]));
    assert_eq!(read_traces(&[0u8; 4096]), Err(MseedError::NotMiniSeed));
    assert_eq!(
        read_traces(b"<html>404 not found</html>"),
        Err(MseedError::NotMiniSeed)
    );
    let mut bad = base(Encoding::Int32, &[1]);
    bad[52] = 19;
    assert_eq!(read_traces(&bad), Err(MseedError::UnsupportedEncoding(19)));
    // Only text records: decodable, but no traces.
    assert_eq!(read_traces(&fixture("text_log.mseed")), Ok(vec![]));
}

const ALL_FIXTURES: [&str; 12] = [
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

fn exercise(buf: &[u8]) {
    // `take` bounds the loop even if the iterator failed to terminate.
    for r in records(buf).take(10_000).flatten() {
        let _ = r.to_trace();
        let _ = r.end();
    }
    let _ = decode(buf);
    let want = one_after_another(buf);
    assert_eq!(bits(read_traces(buf)), want);
    assert_eq!(bits(read_traces_packed(buf)), want);
}

/// A trace with its numbers as bits, so that NaN is equal to itself.
type Bits = (Nslc, u64, u64, Vec<u32>);

fn bits(traces: Result<Vec<Trace>, MseedError>) -> Result<Vec<Bits>, MseedError> {
    let one = |t: Trace| {
        let samples = t.data.iter().map(|v| v.to_bits()).collect();
        (t.nslc, t.start.to_bits(), t.rate.to_bits(), samples)
    };
    Ok(traces?.into_iter().map(one).collect())
}

/// What reading a buffer means: its records in their order, each added to
/// its stream.
fn one_after_another(buf: &[u8]) -> Result<Vec<Bits>, MseedError> {
    let mut streams: BTreeMap<Nslc, TraceBuffer> = BTreeMap::new();
    let mut first_err = None;
    let mut decoded = buf.is_empty();
    for record in records(buf) {
        match record {
            Ok(record) => {
                decoded = true;
                if let Some(trace) = record.to_trace() {
                    streams.entry(trace.nslc.clone()).or_default().insert(trace);
                }
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    if !decoded {
        return Err(first_err.unwrap_or(MseedError::NotMiniSeed));
    }
    let streams = streams.into_values();
    bits(Ok(streams.flat_map(TraceBuffer::into_segments).collect()))
}

/// The records of several streams, version 2 and 3, one of each in turn, with
/// broken ones between them.
#[test]
fn mixed_streams_are_read_as_one_after_another() {
    let opts = |first_seq| WriteOptions {
        encoding: Encoding::Steim2,
        first_seq,
        ..WriteOptions::default()
    };
    let mut buf = Vec::new();
    for i in 0..40 {
        for (k, sta) in ["AAA", "BBB", "CCC"].iter().enumerate() {
            let samples: Vec<i32> = (0..300)
                .map(|j| (i * 300 + j) * (k as i32 + 1) % 977)
                .collect();
            let name = Nslc::new("XX", sta, "", "HHZ");
            // The third stream has gaps.
            let start = T0 + f64::from(i) * [3.0, 3.0, 3.5][k];
            buf.extend(encode_int(&name, start, 100.0, &samples, &opts(1)).unwrap());
        }
        match i {
            7 => buf.extend(fixture("v3_mixed.mseed3")),
            9 | 21 => {
                let mut bad = base(Encoding::Int32, &[1]);
                bad[52] = 19;
                buf.extend(bad);
            }
            11 => buf.extend(fixture("anmo_bhz.mseed")),
            30 => buf.extend([0; 100]),
            _ => {}
        }
    }
    exercise(&buf);
    let packed = read_traces_packed(&buf).unwrap();
    let held = |sta: &str| {
        packed
            .iter()
            .filter(|t| t.nslc.sta == sta)
            .collect::<Vec<_>>()
    };
    assert_eq!((held("AAA").len(), held("CCC").len()), (1, 40));
    assert_eq!(held("AAA")[0].len(), 12_000);
    assert!(held("AAA")[0].data.is_packed());
}

#[test]
fn fuzz_truncation_never_panics() {
    for name in ALL_FIXTURES {
        let buf = fixture(name);
        let step = if buf.len() > 2048 { 7 } else { 1 };
        for n in (0..buf.len()).step_by(step) {
            exercise(&buf[..n]);
            exercise(&buf[n..]);
        }
    }
}

#[test]
fn fuzz_mutation_never_panics() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for name in ALL_FIXTURES {
        let orig = fixture(name);
        for _ in 0..1500 {
            let mut buf = orig.clone();
            for _ in 0..1 + rng.below(8) {
                let i = rng.below(buf.len());
                // Bias towards header bytes where the branches are.
                let i = if rng.below(2) == 0 {
                    i % 72.min(buf.len())
                } else {
                    i
                };
                buf[i] = rng.next() as u8;
            }
            exercise(&buf);
        }
    }
    // Pure noise, with occasional header-like prefixes.
    for k in 0..300 {
        let mut buf: Vec<u8> = (0..rng.below(3000)).map(|_| rng.next() as u8).collect();
        if k % 3 == 0 && buf.len() > 64 {
            buf[..8].copy_from_slice(b"000001D ");
            buf[20..24].copy_from_slice(&[0x07, 0xe8, 0x00, 0x5d]);
            buf[24..27].fill(1);
            buf[28..30].fill(0);
        }
        if k % 3 == 1 && buf.len() > 64 {
            buf[..3].copy_from_slice(b"MS\x03");
            buf[4..8].fill(0);
            buf[8..12].copy_from_slice(&[0xe8, 0x07, 0x5d, 0x00]);
            buf[12..15].fill(1);
        }
        exercise(&buf);
    }
}
