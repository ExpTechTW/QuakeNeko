//! Golden tests: real records (EarthScope FDSN) and ObsPy/pymseed-written
//! variants, compared field by field and sample by sample with the
//! independent decoders' output (see tests/fixtures/README.md).

mod common;

use common::{Samples, expected, fixture, us};
use qn_core::Nslc;
use qn_mseed::{Encoding, Header, Payload, decode, read_traces, records};

const V2_FIXTURES: [&str; 11] = [
    "anmo_bhz",
    "anmo_float32_be",
    "anmo_float64_le",
    "anmo_int16_be",
    "anmo_int32_le",
    "anmo_steim1_be",
    "anmo_steim2_le",
    "text_log",
    "tw_bhz",
    "tw_bhz_q",
    "tw_steim2_4096",
];

fn assert_samples(p: &Payload, s: &Samples, ctx: &str) {
    match (p, s) {
        (Payload::Int(v), Samples::Int(e)) => {
            let v: Vec<i64> = v.iter().map(|&x| x as i64).collect();
            assert_eq!(&v, e, "{ctx}");
        }
        (Payload::Float(v), Samples::Float(e)) => {
            let v: Vec<f64> = v.iter().map(|&x| x as f64).collect();
            assert_eq!(&v, e, "{ctx}");
        }
        (Payload::Double(v), Samples::Float(e)) => assert_eq!(v, e, "{ctx}"),
        (Payload::Text(t), Samples::Text(e)) => assert_eq!(t.as_bytes(), &e[..], "{ctx}"),
        _ => panic!("{ctx}: payload kind {p:?} vs expected {s:?}"),
    }
}

#[test]
fn v2_fixtures_match_obspy_exactly() {
    for name in V2_FIXTURES {
        let buf = fixture(&format!("{name}.mseed"));
        let exp = expected(&format!("{name}.expected.txt"), 6);
        let recs: Vec<_> = records(&buf).collect::<Result<_, _>>().unwrap();
        assert_eq!(recs.len(), exp.len(), "{name}: record count");
        let mut offset = 0;
        for (i, (r, e)) in recs.iter().zip(&exp).enumerate() {
            let ctx = format!("{name} record {i}");
            assert_eq!(r.seq, Some(e.field(0).parse().unwrap()), "{ctx}");
            assert_eq!(r.nslc, Nslc::parse(e.field(2)).unwrap(), "{ctx}");
            assert_eq!(
                us(r.start),
                e.field(3).parse::<i64>().unwrap(),
                "{ctx}: start"
            );
            assert_eq!(r.rate, e.field(4).parse::<f64>().unwrap(), "{ctx}: rate");
            assert_eq!(
                r.sample_count,
                e.field(5).parse::<usize>().unwrap(),
                "{ctx}"
            );
            assert_eq!(r.payload.len(), r.sample_count, "{ctx}");
            assert_eq!(r.encoding.code().to_string(), e.field(6), "{ctx}");
            assert_eq!(r.record_len.to_string(), e.field(7), "{ctx}");
            assert!(r.warnings.is_empty(), "{ctx}: {:?}", r.warnings);
            let Header::V2(h) = &r.header else {
                panic!("{ctx}: not v2")
            };
            assert_eq!(h.quality.to_string(), e.field(1), "{ctx}");
            assert_eq!(h.big_endian, e.field(8) == ">", "{ctx}: byte order");
            assert_eq!(h.data_big_endian, h.big_endian, "{ctx}");
            assert_samples(&r.payload, &e.samples, &ctx);
            // decode() on the same bytes agrees with the iterator.
            assert_eq!(&decode(&buf[offset..]).unwrap(), r, "{ctx}: decode()");
            offset += r.record_len;
        }
        assert_eq!(offset, buf.len(), "{name}");
    }
}

#[test]
fn real_anmo_records_have_expected_header_details() {
    let buf = fixture("anmo_bhz.mseed");
    let r = decode(&buf).unwrap();
    assert_eq!(r.nslc, Nslc::new("IU", "ANMO", "00", "BHZ"));
    assert_eq!(r.encoding, Encoding::Steim2);
    assert_eq!(r.version(), 2);
    let Header::V2(h) = &r.header else { panic!() };
    assert_eq!(h.blockettes, vec![1000, 1001]);
    assert_eq!(h.timing_quality, Some(100));
    assert_eq!(h.io_flags, 0x20);
    assert_eq!(h.activity_flags, 0);
    assert_eq!(h.time_correction, 0);
    assert!(!h.correction_applied);
    // 2024-04-02T23:58:00.019538Z
    assert_eq!(
        qn_core::time::format_iso(r.start),
        "2024-04-02T23:58:00.019Z"
    );
    assert_eq!(us(r.start), 1_712_102_280_019_538);
    assert_eq!(h.microseconds, 38);
}

#[test]
fn blockette_100_overrides_factor_and_multiplier() {
    let r = decode(&fixture("tw_bhz_q.mseed")).unwrap();
    let Header::V2(h) = &r.header else { panic!() };
    assert_eq!(h.blockettes, vec![1000, 100]);
    assert_eq!(h.timing_quality, None);
    assert_eq!(r.rate, 20.000_001_907_348_633); // f32 20.000002, not 32760/1638 = 20
    assert_eq!(r.nslc.loc, "");
}

#[test]
fn read_traces_merges_real_records() {
    let buf = fixture("anmo_bhz.mseed");
    let exp = expected("anmo_bhz.expected.txt", 6);
    let traces = read_traces(&buf).unwrap();
    assert_eq!(traces.len(), 1);
    let t = &traces[0];
    assert_eq!(t.nslc, Nslc::new("IU", "ANMO", "00", "BHZ"));
    assert_eq!(t.rate, 40.0);
    assert_eq!(t.len(), 4800);
    assert_eq!(us(t.start), 1_712_102_280_019_538);
    let all: Vec<f32> = exp
        .iter()
        .flat_map(|e| match &e.samples {
            Samples::Int(v) => v.iter().map(|&x| x as f32).collect::<Vec<_>>(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(t.data, all);

    // Two streams, records interleaved and repeated, mixed lengths.
    let mut mixed = Vec::new();
    let tw = fixture("tw_bhz.mseed");
    for i in 0..6 {
        mixed.extend_from_slice(&tw[i * 512..(i + 1) * 512]);
        mixed.extend_from_slice(&buf[i * 512..(i + 1) * 512]);
    }
    mixed.extend_from_slice(&buf[..]); // duplicates are dropped
    mixed.extend_from_slice(&fixture("text_log.mseed")); // text is skipped
    let traces = read_traces(&mixed).unwrap();
    assert_eq!(traces.len(), 2);
    assert_eq!(traces[0].nslc.to_string(), "IU.ANMO.00.BHZ");
    assert_eq!(traces[0].len(), 4800);
    assert_eq!(traces[1].nslc.to_string(), "TW.NACB..BHZ");
    // The TW request has a 32.6 s gap after the strong motion; one segment here.
    let tw_total: usize = expected("tw_bhz.expected.txt", 6)
        .iter()
        .map(|e| e.field(5).parse::<usize>().unwrap())
        .sum();
    let tw_traces = read_traces(&tw).unwrap();
    assert_eq!(tw_traces.iter().map(|t| t.len()).sum::<usize>(), tw_total);
    assert_eq!(traces[1].len(), tw_total);
}

#[test]
fn large_counts_are_exact_in_payload() {
    // The Hualien M7.4 record at NACB exceeds 2^24 counts: exact as i32.
    let r = decode(&fixture("tw_bhz.mseed")[512..]).unwrap();
    let Payload::Int(v) = &r.payload else {
        panic!()
    };
    let max = v.iter().map(|x| x.abs()).max().unwrap();
    let all = expected("tw_bhz.expected.txt", 6);
    let Samples::Int(e) = &all[1].samples else {
        panic!()
    };
    assert_eq!(v.iter().map(|&x| x as i64).collect::<Vec<_>>(), *e);
    assert!(max > 1 << 24, "max {max}");
}

#[test]
fn v3_fixture_matches_pymseed_exactly() {
    let buf = fixture("v3_mixed.mseed3");
    let exp = expected("v3_mixed.expected.txt", 4);
    let recs: Vec<_> = records(&buf).collect::<Result<_, _>>().unwrap();
    assert_eq!(recs.len(), exp.len());
    let mut offset = 0;
    for (i, (r, e)) in recs.iter().zip(&exp).enumerate() {
        let ctx = format!("v3 record {i}");
        let Header::V3(h) = &r.header else {
            panic!("{ctx}")
        };
        assert_eq!(h.sid, e.field(0), "{ctx}");
        assert_eq!(r.nslc, qn_mseed::sid_to_nslc(e.field(0)).unwrap(), "{ctx}");
        let ns: i64 = e.field(1).parse().unwrap();
        assert_eq!(us(r.start), (ns + 500).div_euclid(1000), "{ctx}: start");
        assert_eq!(r.rate, e.field(2).parse::<f64>().unwrap(), "{ctx}: rate");
        assert_eq!(r.sample_count.to_string(), e.field(3), "{ctx}");
        assert_eq!(r.encoding.code().to_string(), e.field(4), "{ctx}");
        assert_eq!(r.record_len.to_string(), e.field(5), "{ctx}");
        assert_eq!(h.publication_version.to_string(), e.field(6), "{ctx}");
        assert_eq!(format!("{:08x}", h.crc), e.field(7), "{ctx}");
        assert_eq!(h.flags.to_string(), e.field(8), "{ctx}");
        let extra = if h.extra_headers.is_empty() {
            "-"
        } else {
            h.extra_headers.as_str()
        };
        assert_eq!(extra, e.field(9), "{ctx}");
        assert_eq!(r.seq, None);
        assert!(r.warnings.is_empty(), "{ctx}");
        assert_samples(&r.payload, &e.samples, &ctx);
        assert_eq!(&decode(&buf[offset..]).unwrap(), r, "{ctx}");
        offset += r.record_len;
    }
    assert_eq!(offset, buf.len());
    // Spot checks: empty location, period-coded rate, extended channel code.
    assert_eq!(recs[2].nslc, Nslc::new("TW", "NACB", "", "BHZ"));
    assert_eq!(recs[5].rate, 0.1);
    assert_eq!(recs[8].nslc.cha, "B_H_ZZ");
    assert_eq!(
        recs[7].payload.as_text(),
        Some("QuakeNeko miniSEED 3 text record\n")
    );
}

#[test]
fn v3_and_v2_mixed_in_one_buffer() {
    let v3 = fixture("v3_mixed.mseed3");
    let v2 = fixture("anmo_bhz.mseed");
    let mut buf = Vec::new();
    buf.extend_from_slice(&v2[..1024]);
    buf.extend_from_slice(&v3[..189 + 509]); // two v3 ANMO records = first two v2 records
    buf.extend_from_slice(&[0u8; 100]); // padding
    buf.extend_from_slice(&v2[1024..]);
    let versions: Vec<u8> = records(&buf).map(|r| r.unwrap().version()).collect();
    assert_eq!(versions, vec![2, 2, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2]);
    let t = read_traces(&buf).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].len(), 4800);
    assert_eq!(t[0], read_traces(&v2).unwrap()[0]);
}
