//! Shared helpers: the fixture reader and the synthetic-waveform generator of
//! `fixtures/gen_gdms/cmd/gen/main.go` (`generate`), reproduced exactly.
#![allow(dead_code)]

use qn_core::{Nslc, ResponseUnits, StationId, Trace};
use qn_magnitude::{ChannelResponse, Component, Instrument3C, MlSite, MwSite, PdSite};
use serde_json::Value;
use std::f64::consts::PI;

pub fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A number from the fixture: `null` = NaN, `"inf"`/`"-inf"` = ±∞.
pub fn num(v: &Value) -> f64 {
    match v {
        Value::Null => f64::NAN,
        Value::String(s) if s == "inf" => f64::INFINITY,
        Value::String(s) if s == "-inf" => f64::NEG_INFINITY,
        _ => v.as_f64().unwrap_or_else(|| panic!("not a number: {v}")),
    }
}

pub fn nums(v: &Value) -> Vec<f64> {
    v.as_array()
        .map(|a| a.iter().map(num).collect())
        .unwrap_or_default()
}

pub fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

/// Splits a skip list into the stations beyond the distance cut-off
/// (`"{sta}: beyond N km"`) and the rest. gdms-eq drops out-of-range stations
/// without a word, so only the rest is compared with its skip lists.
pub fn split_beyond(skipped: &[String]) -> (Vec<String>, Vec<String>) {
    skipped.iter().cloned().partition(|s| {
        s.split_once(": ")
            .is_some_and(|(_, why)| why.starts_with("beyond "))
    })
}

/// gdms-eq's words for the coverage reasons the port words more precisely:
/// a record that starts too late (`record starts 8.0 s before P (needs
/// 22 s)`) or ends early (`record ends before the signal window`) is
/// gdms-eq's one `record does not cover {covers}` (`noise and signal
/// windows` for ML, `P window` for Pd) — the same skip, said more exactly.
/// Anything else in `text` is kept as it is.
pub fn gdms_reason(text: &str, covers: &str) -> String {
    let gdms = format!("record does not cover {covers}");
    let mut out = text.replace("record ends before the signal window", &gdms);
    while let Some(i) = out.find("record starts ") {
        let Some(j) = out[i..].find(" s)").map(|j| i + j + 3) else {
            break;
        };
        out.replace_range(i..j, &gdms);
    }
    out
}

/// [`gdms_reason`] on each entry of a skip list.
pub fn gdms_reasons(skipped: &[String], covers: &str) -> Vec<String> {
    skipped.iter().map(|s| gdms_reason(s, covers)).collect()
}

/// `|a − b| <= tol · max(|b|, 1)`, with NaN = NaN and ∞ = ∞.
pub fn close(a: f64, b: f64, tol: f64) -> bool {
    (a.is_nan() && b.is_nan()) || a == b || (a - b).abs() <= tol * b.abs().max(1.0)
}

/// Go's `generate(c CompGen, n, rate)`.
pub fn generate(c: &Value, n: usize, rate: f64) -> Vec<i32> {
    let mut s = c["seed"].as_u64().unwrap();
    let noise = num(&c["noise"]);
    let offset = num(&c["offset"]);
    let micro: Vec<(f64, f64)> = c["micro"]
        .as_array()
        .map(|a| a.iter().map(|m| (num(&m[0]), num(&m[1]))).collect())
        .unwrap_or_default();
    let waves: Vec<[f64; 5]> = c["waves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            [
                num(&w["t0"]),
                num(&w["tau"]),
                num(&w["amp"]),
                num(&w["fc"]),
                num(&w["shift"]),
            ]
        })
        .collect();
    (0..n)
        .map(|i| {
            let t = i as f64 / rate;
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let u = (s >> 11) as f64 / 9007199254740992.0;
            let mut v = offset + noise * (2.0 * u - 1.0);
            for &(a, f) in &micro {
                v += a * (2.0 * PI * f * t).sin();
            }
            for &[t0, tau, amp, fc, shift] in &waves {
                if t < t0 {
                    continue;
                }
                let d = t - t0;
                let env = (1.0 - (-d / 0.1).exp()) * (-d / tau).exp();
                let mut sum = 0.0;
                for k in 0..18 {
                    let f = 10f64.powf(-0.7 + 0.1 * k as f64);
                    let a = amp * (2.0 * PI * f) / (1.0 + (f / fc) * (f / fc));
                    sum += a * (2.0 * PI * f * d + 1.3 * k as f64 + shift).sin();
                }
                v += env * sum;
            }
            v.round() as i32
        })
        .collect()
}

/// The fixture's instruments for one station, as qn-magnitude inputs, after
/// checking each generated component against Go's checksum.
pub fn instruments(st: &Value) -> Vec<Instrument3C> {
    let code = st["code"].as_str().unwrap();
    st["instruments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ins| {
            let spec = &ins["spec"];
            let rate = num(&spec["rate"]);
            let n = ins["n"].as_u64().unwrap() as usize;
            let start = num(&ins["start"]);
            let gap = spec["gap_at"].as_i64().unwrap();
            let units = spec["units"].as_str().unwrap();
            let response = (!units.is_empty()).then(|| {
                let (units, per_si) = ResponseUnits::from_seed(units);
                ChannelResponse {
                    sensitivity: num(&spec["sensitivity"]) * per_si,
                    units,
                    paz: None,
                }
            });
            let band = spec["band"].as_str().unwrap();
            let loc = spec["location"].as_str().unwrap();
            let comp = |c: &str| {
                let counts = generate(&ins["gen"][c], n, rate);
                let (s, s2) = counts.iter().fold((0.0, 0.0), |(s, s2), &v| {
                    (s + v as f64, s2 + (v as f64) * (v as f64))
                });
                let want = nums(&ins["checksum"][c]);
                assert_eq!(
                    (s, s2),
                    (want[0], want[1]),
                    "{code} {band}{c}: generator differs from Go"
                );
                let mut data: Vec<f32> = counts.iter().map(|&v| v as f32).collect();
                if gap >= 0 {
                    data[gap as usize] = f32::NAN;
                }
                Some(Component {
                    trace: Trace::new(
                        Nslc::new("TW", code, loc, &format!("{band}{c}")),
                        start,
                        rate,
                        data,
                    ),
                    response: response.clone(),
                })
            };
            Instrument3C {
                id: ins["id"].as_str().unwrap().to_string(),
                borehole: spec["borehole"].as_bool().unwrap(),
                z: comp("Z"),
                n: comp("N"),
                e: comp("E"),
            }
        })
        .collect()
}

pub struct Sites<'a> {
    pub ml: Vec<MlSite<'a>>,
    pub pd: Vec<PdSite<'a>>,
    pub mw: Vec<MwSite<'a>>,
}

/// Every station's instruments ([`instruments`]), in the fixture's order:
/// what [`sites`] borrows.
pub fn station_instruments(fx: &Value) -> Vec<Vec<Instrument3C>> {
    fx["stations"]
        .as_array()
        .unwrap()
        .iter()
        .map(instruments)
        .collect()
}

pub fn sites<'a>(fx: &Value, insts: &'a [Vec<Instrument3C>]) -> Sites<'a> {
    let mut out = Sites {
        ml: vec![],
        pd: vec![],
        mw: vec![],
    };
    for (st, inst) in fx["stations"].as_array().unwrap().iter().zip(insts) {
        let id = StationId::new("TW", st["code"].as_str().unwrap());
        let (delta, r, tp, ts) = (
            num(&st["delta"]),
            num(&st["r"]),
            num(&st["tp"]),
            num(&st["ts"]),
        );
        let until = (!st["until"].is_null()).then(|| num(&st["until"]));
        out.ml.push(MlSite {
            station: id.clone(),
            lat: 0.0,
            lon: 0.0,
            delta_km: delta,
            r_km: r,
            tp,
            ts,
            until,
            instruments: inst,
        });
        out.pd.push(PdSite {
            station: id.clone(),
            instruments: inst,
            r_km: r,
            tp: num(&st["tp_pick"]),
            ts: Some(ts),
            until,
            picked: true,
        });
        out.mw.push(MwSite {
            station: id,
            instruments: inst,
            r_km: r,
            tp,
            ts,
            until,
        });
    }
    out
}
