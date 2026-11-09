//! miniSEED 2 writer: round trips through the decoder for every encoding and
//! record length, timing, sequence numbers, rates, gaps and errors.

mod common;

use common::{Rng, us};
use qn_core::{Nslc, Trace};
use qn_mseed::{
    Encoding, Header, MseedError, Payload, Record, WriteOptions, decode, encode_int, read_traces,
    records, write_text, write_trace, write_traces,
};

const T0: f64 = 1_712_102_289.123_456; // 2024-04-02T23:58:09.123456Z

fn nslc() -> Nslc {
    Nslc::new("TW", "NACB", "", "HHZ")
}

fn all(buf: &[u8]) -> Vec<Record> {
    records(buf).collect::<Result<_, _>>().unwrap()
}

fn noise(n: usize, amp: i64, seed: u64) -> Vec<i32> {
    let mut rng = Rng(seed);
    let mut x = 0i64;
    (0..n)
        .map(|_| {
            x += (rng.next() % (2 * amp as u64 + 1)) as i64 - amp;
            x = x.clamp(-(1 << 28), 1 << 28);
            x as i32
        })
        .collect()
}

#[test]
fn integer_round_trips_every_encoding_and_length() {
    let x = noise(5000, 3000, 7);
    for enc in [Encoding::Steim1, Encoding::Steim2, Encoding::Int32] {
        for len in [512, 4096] {
            let opts = WriteOptions {
                encoding: enc,
                record_len: len,
                ..Default::default()
            };
            let buf = encode_int(&nslc(), T0, 100.0, &x, &opts).unwrap();
            assert_eq!(buf.len() % len, 0);
            let recs = all(&buf);
            assert!(recs.len() > 1, "{enc} {len}");
            let mut got = Vec::new();
            for (i, r) in recs.iter().enumerate() {
                assert_eq!(r.record_len, len);
                assert_eq!(r.encoding, enc);
                assert_eq!(r.nslc, nslc());
                assert_eq!(r.rate, 100.0);
                assert_eq!(r.seq, Some(i as u32 + 1));
                assert!(r.warnings.is_empty());
                // Sample k of the series is at T0 + k / rate, to the microsecond.
                assert_eq!(
                    us(r.start),
                    us(T0 + got.len() as f64 / 100.0),
                    "{enc} {len} rec {i}"
                );
                let Header::V2(h) = &r.header else { panic!() };
                assert_eq!(h.blockettes, vec![1000, 1001]);
                assert!(h.big_endian && h.data_big_endian);
                assert_eq!(h.quality, 'D');
                let Payload::Int(v) = &r.payload else {
                    panic!()
                };
                got.extend_from_slice(v);
            }
            assert_eq!(got, x, "{enc} {len}");
        }
    }
}

#[test]
fn steim_records_are_full_and_frame_counts_set() {
    let x = noise(3000, 50, 3);
    let buf = encode_int(&nslc(), T0, 100.0, &x, &WriteOptions::default()).unwrap();
    let recs = all(&buf);
    for i in 0..recs.len() {
        // B1001 frame count = used frames; all but the last record use all 7.
        let frames = buf[i * 512 + 63];
        if i + 1 < recs.len() {
            assert_eq!(frames, 7);
        } else {
            assert!((1..=7).contains(&frames));
        }
    }
}

#[test]
fn extremes() {
    let x = vec![i32::MIN, i32::MAX, 0, -1, 1, i32::MAX, i32::MIN, 12_345];
    for enc in [Encoding::Steim1, Encoding::Int32] {
        let opts = WriteOptions {
            encoding: enc,
            ..Default::default()
        };
        let buf = encode_int(&nslc(), T0, 1.0, &x, &opts).unwrap();
        assert_eq!(
            decode(&buf).unwrap().payload,
            Payload::Int(x.clone()),
            "{enc}"
        );
    }
    let lim = 1 << 28;
    let y = vec![-lim, lim - 1, -lim, lim - 1, 0];
    let buf = encode_int(&nslc(), T0, 1.0, &y, &WriteOptions::default()).unwrap();
    assert_eq!(decode(&buf).unwrap().payload, Payload::Int(y));
    let err = encode_int(&nslc(), T0, 1.0, &[0, 1 << 29], &WriteOptions::default());
    assert!(matches!(err, Err(MseedError::Encode(_))));
    let i16opts = WriteOptions {
        encoding: Encoding::Int16,
        record_len: 256,
        ..Default::default()
    };
    let z: Vec<i32> = vec![-32_768, 32_767, 0, -1];
    let buf = encode_int(&nslc(), T0, 1.0, &z, &i16opts).unwrap();
    assert_eq!(decode(&buf).unwrap().payload, Payload::Int(z));
    assert!(matches!(
        encode_int(&nslc(), T0, 1.0, &[40_000], &i16opts),
        Err(MseedError::Encode(_))
    ));
}

#[test]
fn float_round_trips() {
    let data: Vec<f32> = (0..700)
        .map(|i| (i as f32 * 0.37).sin() * 1e-3 + i as f32)
        .collect();
    let t = Trace::new(nslc(), T0, 200.0, data.clone());
    for enc in [Encoding::Float32, Encoding::Float64] {
        for len in [512, 4096] {
            let opts = WriteOptions {
                encoding: enc,
                record_len: len,
                ..Default::default()
            };
            let buf = write_trace(&t, &opts).unwrap();
            let back = read_traces(&buf).unwrap();
            assert_eq!(back.len(), 1);
            assert_eq!(back[0].data, data, "{enc} {len}");
            assert_eq!(us(back[0].start), us(T0));
            let r = decode(&buf).unwrap();
            assert!(matches!(
                (&r.payload, enc),
                (Payload::Float(_), Encoding::Float32) | (Payload::Double(_), Encoding::Float64)
            ));
        }
    }
    // Integers written as floats.
    let opts = WriteOptions {
        encoding: Encoding::Float64,
        ..Default::default()
    };
    let buf = encode_int(&nslc(), T0, 1.0, &[1, -2, 3], &opts).unwrap();
    assert_eq!(
        decode(&buf).unwrap().payload,
        Payload::Double(vec![1.0, -2.0, 3.0])
    );
    let opts = WriteOptions {
        encoding: Encoding::Float32,
        ..Default::default()
    };
    let buf = encode_int(&nslc(), T0, 1.0, &[1, -2, 3], &opts).unwrap();
    assert_eq!(
        decode(&buf).unwrap().payload,
        Payload::Float(vec![1.0, -2.0, 3.0])
    );
}

#[test]
fn trace_samples_are_rounded_for_integer_encodings() {
    let t = Trace::new(nslc(), T0, 50.0, vec![0.4, 0.6, -0.6, -1.5, 2.5, 1e6]);
    let buf = write_trace(&t, &WriteOptions::default()).unwrap();
    assert_eq!(
        decode(&buf).unwrap().payload,
        Payload::Int(vec![0, 1, -1, -2, 3, 1_000_000])
    );
    let big = Trace::new(nslc(), T0, 50.0, vec![3e9]);
    assert!(matches!(
        write_trace(&big, &WriteOptions::default()),
        Err(MseedError::Encode(_))
    ));
}

#[test]
fn sample_rates_and_blockette_100() {
    for (rate, b100) in [
        (100.0, false),
        (40.0, false),
        (1.0, false),
        (0.1, false),
        (0.05, false),
        (2.0 / 3.0, false),
        (20.000_001_907_348_633, true),
        (1e-6, true),
    ] {
        let buf = encode_int(&nslc(), T0, rate, &[1, 2, 3, 4], &WriteOptions::default()).unwrap();
        let r = decode(&buf).unwrap();
        // Blockette 100 carries an f32.
        let want = if b100 { rate as f32 as f64 } else { rate };
        assert_eq!(r.rate, want, "rate {rate}");
        let Header::V2(h) = &r.header else { panic!() };
        assert_eq!(h.blockettes.contains(&100), b100, "rate {rate}");
        assert_eq!(r.payload, Payload::Int(vec![1, 2, 3, 4]));
    }
}

#[test]
fn nan_gaps_split_into_separate_series() {
    let mut data: Vec<f32> = (0..300).map(|i| i as f32).collect();
    for v in &mut data[100..150] {
        *v = f32::NAN;
    }
    data[299] = f32::INFINITY;
    data[0] = f32::NAN;
    let t = Trace::new(nslc(), T0, 10.0, data);
    let buf = write_trace(&t, &WriteOptions::default()).unwrap();
    let back = read_traces(&buf).unwrap();
    assert_eq!(back.len(), 2);
    assert_eq!(us(back[0].start), us(T0 + 0.1));
    assert_eq!(back[0].data, (1..100).map(|i| i as f32).collect::<Vec<_>>());
    assert_eq!(us(back[1].start), us(T0 + 15.0));
    assert_eq!(
        back[1].data,
        (150..299).map(|i| i as f32).collect::<Vec<_>>()
    );
    // Sequence numbers continue across the runs.
    let seqs: Vec<_> = all(&buf).iter().map(|r| r.seq.unwrap()).collect();
    assert_eq!(seqs, (1..=seqs.len() as u32).collect::<Vec<_>>());
    // All-NaN and empty traces write nothing.
    let empty = Trace::new(nslc(), T0, 10.0, vec![f32::NAN; 5]);
    assert_eq!(write_trace(&empty, &WriteOptions::default()), Ok(vec![]));
    assert_eq!(
        encode_int(&nslc(), T0, 10.0, &[], &WriteOptions::default()),
        Ok(vec![])
    );
}

#[test]
fn sequence_numbers_wrap_and_continue_across_traces() {
    let x = noise(2000, 2000, 11);
    let opts = WriteOptions {
        encoding: Encoding::Int32,
        first_seq: 999_998,
        ..Default::default()
    };
    let buf = encode_int(&nslc(), T0, 100.0, &x[..300], &opts).unwrap();
    let seqs: Vec<_> = all(&buf).iter().map(|r| r.seq.unwrap()).collect();
    assert_eq!(seqs, vec![999_998, 999_999, 1]);
    assert_eq!(&buf[1024..1030], b"000001");

    let a = Trace::new(
        nslc(),
        T0,
        100.0,
        x[..1000].iter().map(|&v| v as f32).collect(),
    );
    let b = Trace::new(
        Nslc::new("IU", "ANMO", "00", "BHZ"),
        T0,
        40.0,
        vec![1.0; 500],
    );
    let buf = write_traces(&[a.clone(), b.clone()], Encoding::Steim2, 512).unwrap();
    let recs = all(&buf);
    let seqs: Vec<_> = recs.iter().map(|r| r.seq.unwrap()).collect();
    assert_eq!(seqs, (1..=recs.len() as u32).collect::<Vec<_>>());
    let back = read_traces(&buf).unwrap();
    assert_eq!(back.len(), 2);
    assert_eq!(back[0].data, b.data); // IU sorts before TW
    assert_eq!(back[1].data, a.data);
    assert_eq!(write_traces(&[], Encoding::Steim2, 512), Ok(vec![]));
}

#[test]
fn text_records_round_trip() {
    let text = "<?xml version=\"1.0\"?><seedlink>".to_string()
        + &"<station name=\"ÄBC\" />".repeat(60)
        + "</seedlink>";
    let buf = write_text(&Nslc::new("XX", "INFO", "", "INF"), T0, &text, 512, 1).unwrap();
    let recs = all(&buf);
    assert!(recs.len() > 2);
    let joined: String = recs.iter().map(|r| r.payload.as_text().unwrap()).collect();
    assert_eq!(joined, text);
    for r in &recs {
        assert_eq!(r.encoding, Encoding::Text);
        assert_eq!(r.rate, 0.0);
        assert!(r.to_trace().is_none());
        assert_eq!(us(r.start), us(T0));
    }
    assert_eq!(read_traces(&buf), Ok(vec![]));
    assert_eq!(write_text(&nslc(), T0, "", 512, 1), Ok(vec![]));
}

#[test]
fn invalid_options() {
    let x = [1, 2, 3];
    for len in [0, 64, 500, 131_072] {
        let opts = WriteOptions {
            record_len: len,
            ..Default::default()
        };
        assert_eq!(
            encode_int(&nslc(), T0, 1.0, &x, &opts),
            Err(MseedError::InvalidRecordLength(len))
        );
    }
    let opts = WriteOptions {
        quality: 'X',
        ..Default::default()
    };
    assert!(matches!(
        encode_int(&nslc(), T0, 1.0, &x, &opts),
        Err(MseedError::Encode(_))
    ));
    for bad in [
        Nslc::new("TOO", "ANMO", "", "BHZ"),
        Nslc::new("IU", "TOOLONG", "", "BHZ"),
        Nslc::new("IU", "ANMO", "000", "BHZ"),
        Nslc::new("IU", "ANMO", "", "BHZZ"),
        Nslc::new("IU", "ÄNMO", "", "BHZ"),
    ] {
        assert!(
            matches!(
                encode_int(&bad, T0, 1.0, &x, &WriteOptions::default()),
                Err(MseedError::Encode(_))
            ),
            "{bad}"
        );
    }
    for rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            encode_int(&nslc(), T0, rate, &x, &WriteOptions::default()),
            Err(MseedError::Encode(_))
        ));
    }
    assert!(matches!(
        encode_int(&nslc(), -3e9, 1.0, &x, &WriteOptions::default()),
        Err(MseedError::Encode(_))
    ));
    for enc in [Encoding::Text, Encoding::Int24] {
        let opts = WriteOptions {
            encoding: enc,
            ..Default::default()
        };
        assert!(
            matches!(
                encode_int(&nslc(), T0, 1.0, &x, &opts),
                Err(MseedError::Encode(_))
            ),
            "{enc}"
        );
    }
}

#[test]
fn tiny_and_huge_records() {
    let x = noise(70_000, 3, 5);
    let opts = WriteOptions {
        record_len: 128,
        ..Default::default()
    };
    let buf = encode_int(&nslc(), T0, 100.0, &x[..500], &opts).unwrap();
    let got: Vec<i32> = all(&buf)
        .iter()
        .flat_map(|r| r.payload.clone().to_f32().unwrap())
        .map(|v| v as i32)
        .collect();
    assert_eq!(got, x[..500]);
    // 64 KiB Steim-2 records: the 16-bit sample count caps each record at 65535.
    let opts = WriteOptions {
        record_len: 65_536,
        ..Default::default()
    };
    let buf = encode_int(&nslc(), T0, 100.0, &x, &opts).unwrap();
    let recs = all(&buf);
    assert_eq!(recs[0].sample_count, 65_535);
    let got: Vec<i32> = recs
        .iter()
        .flat_map(|r| match &r.payload {
            Payload::Int(v) => v.clone(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(got, x);
}

/// Writes files for an external cross-check with ObsPy (see the fixture
/// README). Run with `cargo test -p qn-mseed --test writer -- --ignored`.
#[test]
#[ignore = "writes files for a manual ObsPy cross-check"]
fn write_files_for_obspy_check() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/qn-mseed-writer-check");
    std::fs::create_dir_all(&dir).unwrap();
    let anmo = read_traces(&common::fixture("anmo_bhz.mseed")).unwrap();
    for (enc, len, name) in [
        (Encoding::Steim2, 512, "steim2_512.mseed"),
        (Encoding::Steim1, 4096, "steim1_4096.mseed"),
        (Encoding::Int32, 512, "int32_512.mseed"),
        (Encoding::Float32, 512, "float32_512.mseed"),
    ] {
        let mut t = anmo[0].clone();
        t.start += 0.000_017; // exercise the B1001 microsecond offset
        std::fs::write(dir.join(name), write_traces(&[t], enc, len).unwrap()).unwrap();
    }
}
