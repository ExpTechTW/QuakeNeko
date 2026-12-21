//! Event files: QuakeNeko's own JSON, a versioned document around the serde
//! form of [`qn_core::Event`].
//!
//! ```json
//! {"format": "quakeneko.events", "version": 1, "generator": "qn-pipeline 0.1.0",
//!  "events": [ { "id": "…", "picks": [ … ], "origin": { … }, "magnitudes": [ … ], "comment": "" } ]}
//! ```
//!
//! JSON has no NaN: the locator's "undetermined" values (ERH/ERZ of a poorly
//! constrained solution, an arrival's residual where the model has no time,
//! …) are written as `null` and read back as NaN wherever a number is
//! expected (and as "none" where the field is optional). Infinities become
//! NaN the same way. A bare event object or a bare array of events (version
//! 0, what `serde_json` writes for the types directly) is read too.

use std::path::Path;

use qn_core::Event;
use serde::de::{
    self, DeserializeSeed, Deserializer, EnumAccess, IntoDeserializer, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{PipelineError, Result};

/// The document's `format` field.
pub const EVENT_FORMAT: &str = "quakeneko.events";
/// The newest document version this build writes and reads.
pub const EVENT_VERSION: u32 = 1;

#[derive(Serialize)]
struct DocOut<'a> {
    format: &'a str,
    version: u32,
    generator: String,
    events: &'a [Event],
}

#[derive(Deserialize)]
struct DocIn {
    format: String,
    version: u32,
    events: Vec<Event>,
}

/// Writes events as a versioned document (pretty-printed).
pub fn events_to_json(events: &[Event]) -> Result<String> {
    Ok(serde_json::to_string_pretty(&DocOut {
        format: EVENT_FORMAT,
        version: EVENT_VERSION,
        generator: format!("qn-pipeline {}", env!("CARGO_PKG_VERSION")),
        events,
    })?)
}

/// Writes one event as a versioned document.
pub fn event_to_json(event: &Event) -> Result<String> {
    events_to_json(std::slice::from_ref(event))
}

fn from_value<T: for<'de> Deserialize<'de>>(v: &Value) -> Result<T> {
    Ok(T::deserialize(NanDe(v))?)
}

/// Reads events: a document of version ≤ [`EVENT_VERSION`], a bare event
/// or a bare array of events. Errors on malformed JSON, another `format`, a
/// newer version, or fields of the wrong type.
pub fn events_from_json(text: &str) -> Result<Vec<Event>> {
    events_from_value(&serde_json::from_str(text)?)
}

/// [`events_from_json`] of an already parsed document.
fn events_from_value(v: &Value) -> Result<Vec<Event>> {
    match v {
        Value::Array(_) => from_value(v),
        Value::Object(m) if m.contains_key("format") => {
            let fmt = m.get("format").and_then(Value::as_str).unwrap_or("");
            if fmt != EVENT_FORMAT {
                return Err(PipelineError::Format(format!(
                    "format {fmt:?}, expected {EVENT_FORMAT:?}"
                )));
            }
            let ver = m.get("version").and_then(Value::as_u64).unwrap_or(u64::MAX);
            if ver > u64::from(EVENT_VERSION) {
                return Err(PipelineError::Format(format!(
                    "version {ver} is newer than {EVENT_VERSION}"
                )));
            }
            let d: DocIn = from_value(v)?;
            debug_assert_eq!(d.format, EVENT_FORMAT);
            let _ = d.version;
            Ok(d.events)
        }
        Value::Object(_) => Ok(vec![from_value(v)?]),
        _ => Err(PipelineError::Format(
            "expected an events document, an event or an array of events".into(),
        )),
    }
}

/// Reads a document holding exactly one event.
pub fn event_from_json(text: &str) -> Result<Event> {
    one_event(events_from_json(text)?)
}

/// The one event of `v`.
fn one_event(mut v: Vec<Event>) -> Result<Event> {
    if v.len() != 1 {
        return Err(PipelineError::Format(format!(
            "{} events in the document, expected one",
            v.len()
        )));
    }
    Ok(v.remove(0))
}

/// Saves events to a file.
pub fn save_events(path: impl AsRef<Path>, events: &[Event]) -> Result<()> {
    let p = path.as_ref();
    std::fs::write(p, events_to_json(events)?).map_err(|e| PipelineError::io(p, e))
}

/// Loads events from a file.
pub fn load_events(path: impl AsRef<Path>) -> Result<Vec<Event>> {
    let p = path.as_ref();
    let text = std::fs::read_to_string(p).map_err(|e| PipelineError::io(p, e))?;
    events_from_json(&text)
}

// ---------------------------------------------------------------------------
// A deserializer over `serde_json::Value` that reads `null` (and the strings
// "NaN", "Infinity", "-Infinity") as a float where a float is expected.

struct NanDe<'a>(&'a Value);

fn special_float(s: &str) -> Option<f64> {
    match s {
        "NaN" | "nan" => Some(f64::NAN),
        "Infinity" | "inf" => Some(f64::INFINITY),
        "-Infinity" | "-inf" => Some(f64::NEG_INFINITY),
        _ => None,
    }
}

impl<'de> Deserializer<'de> for NanDe<'_> {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> std::result::Result<V::Value, Self::Error> {
        match self.0 {
            Value::Null => v.visit_unit(),
            Value::Bool(b) => v.visit_bool(*b),
            Value::Number(n) => {
                if let Some(u) = n.as_u64() {
                    v.visit_u64(u)
                } else if let Some(i) = n.as_i64() {
                    v.visit_i64(i)
                } else {
                    v.visit_f64(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            Value::String(s) => v.visit_str(s),
            Value::Array(a) => v.visit_seq(Seq(a.iter())),
            Value::Object(m) => v.visit_map(Map {
                iter: m.iter(),
                value: None,
            }),
        }
    }

    fn deserialize_f64<V: Visitor<'de>>(self, v: V) -> std::result::Result<V::Value, Self::Error> {
        match self.0 {
            Value::Null => v.visit_f64(f64::NAN),
            Value::String(s) if special_float(s).is_some() => {
                v.visit_f64(special_float(s).unwrap_or(f64::NAN))
            }
            _ => self.deserialize_any(v),
        }
    }

    fn deserialize_f32<V: Visitor<'de>>(self, v: V) -> std::result::Result<V::Value, Self::Error> {
        self.deserialize_f64(v)
    }

    fn deserialize_option<V: Visitor<'de>>(
        self,
        v: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        match self.0 {
            Value::Null => v.visit_none(),
            _ => v.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        v: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        v.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        v: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        match self.0 {
            Value::String(s) => v.visit_enum(s.as_str().into_deserializer()),
            Value::Object(m) if m.len() == 1 => match m.iter().next() {
                Some((k, val)) => v.visit_enum(Enum {
                    variant: k,
                    value: val,
                }),
                None => Err(de::Error::custom("empty enum object")),
            },
            other => Err(de::Error::custom(format!(
                "expected an enum (string or one-key object), found {other}"
            ))),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

struct Seq<'a>(std::slice::Iter<'a, Value>);

impl<'de> SeqAccess<'de> for Seq<'_> {
    type Error = serde_json::Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> std::result::Result<Option<T::Value>, Self::Error> {
        self.0
            .next()
            .map(|v| seed.deserialize(NanDe(v)))
            .transpose()
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

struct Map<'a> {
    iter: serde_json::map::Iter<'a>,
    value: Option<&'a Value>,
}

impl<'de> MapAccess<'de> for Map<'_> {
    type Error = serde_json::Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> std::result::Result<Option<K::Value>, Self::Error> {
        match self.iter.next() {
            Some((k, v)) => {
                self.value = Some(v);
                seed.deserialize(k.as_str().into_deserializer()).map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        match self.value.take() {
            Some(v) => seed.deserialize(NanDe(v)),
            None => Err(de::Error::custom("value without a key")),
        }
    }
}

struct Enum<'a> {
    variant: &'a str,
    value: &'a Value,
}

impl<'de, 'a> EnumAccess<'de> for Enum<'a> {
    type Error = serde_json::Error;
    type Variant = NanDe<'a>;
    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> std::result::Result<(V::Value, Self::Variant), Self::Error> {
        let v = seed.deserialize(self.variant.into_deserializer())?;
        Ok((v, NanDe(self.value)))
    }
}

impl<'de> VariantAccess<'de> for NanDe<'_> {
    type Error = serde_json::Error;
    fn unit_variant(self) -> std::result::Result<(), Self::Error> {
        match self.0 {
            Value::Null => Ok(()),
            other => Err(de::Error::custom(format!(
                "unit variant with value {other}"
            ))),
        }
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> std::result::Result<T::Value, Self::Error> {
        seed.deserialize(self)
    }
    fn tuple_variant<V: Visitor<'de>>(
        self,
        _len: usize,
        v: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        self.deserialize_any(v)
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        v: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        self.deserialize_any(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{
        Arrival, CmtSolution, DepthSource, Detection, FocalPlane, Hypocenter, MagType, Magnitude,
        Nslc, Origin, Phase, Pick, PickSource, Polarity, SilentStation, StationId,
        StationMagnitude,
    };

    fn sample() -> Event {
        let mut p = Pick::manual(
            Nslc::new("TW", "NACB", "", "HHZ"),
            Phase::P,
            1_790_620_850.123_456,
        );
        p.polarity = Polarity::Down;
        let mut s = Pick::manual(
            Nslc::new("TW", "NACB", "", "HHN"),
            Phase::S,
            1_790_620_855.5,
        );
        s.source = PickSource::Ml("auto".into());
        s.probability = Some(0.61);
        s.weight = 2;
        Event {
            id: "20260928182045.23".into(),
            picks: vec![p, s],
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: 1_790_620_845.234,
                    lat: 23.7438,
                    lon: 121.8059,
                    depth_km: 16.85,
                },
                rms: 0.19,
                erh_km: f64::NAN,
                erz_km: f64::INFINITY,
                gap_deg: 140.0,
                dmin_km: 25.4,
                quality: 'C',
                quality_fit: 'B',
                quality_geometry: 'C',
                n_stations: 1,
                n_p: 1,
                n_s: 1,
                iterations: 7,
                converged: true,
                depth_fixed: false,
                depth_source: DepthSource::Free,
                arrivals: vec![Arrival {
                    pick_index: 0,
                    nslc: Nslc::new("TW", "NACB", "", "HHZ"),
                    phase: Some(Phase::P),
                    distance_km: 25.4,
                    azimuth: 270.0,
                    takeoff: f64::NAN,
                    travel_time: 5.0,
                    residual: -0.12,
                    weight: 1.0,
                    used: true,
                }],
                velocity_model: "Taiwan H14 1-D".into(),
                method: "HYPO71/Geiger".into(),
            }),
            magnitudes: vec![Magnitude {
                mag_type: MagType::ML,
                value: 5.2,
                uncertainty: f64::NAN,
                station_magnitudes: vec![StationMagnitude {
                    station: StationId::new("TW", "NACB"),
                    channel: "HH?".into(),
                    mag_type: MagType::ML,
                    value: 5.1,
                    amplitude: 12.0,
                    period: None,
                    distance_km: 25.4,
                    used: true,
                }],
            }],
            cmt: None,
            wphase: None,
            comment: "test \"quoted\" ünïcode".into(),
            detection: None,
        }
    }

    /// Equality treating NaN (and the infinity written as null) as equal.
    fn same(a: &Event, b: &Event) {
        let mut a = a.clone();
        let mut b = b.clone();
        for e in [&mut a, &mut b] {
            if let Some(o) = e.origin.as_mut() {
                for x in [&mut o.erh_km, &mut o.erz_km] {
                    if !x.is_finite() {
                        *x = -1.0;
                    }
                }
                for ar in &mut o.arrivals {
                    if ar.takeoff.is_nan() {
                        ar.takeoff = -1.0;
                    }
                }
            }
            for m in &mut e.magnitudes {
                if m.uncertainty.is_nan() {
                    m.uncertainty = -1.0;
                }
            }
        }
        assert_eq!(a, b);
    }

    #[test]
    fn round_trip_with_nan() {
        let e = sample();
        let text = event_to_json(&e).unwrap();
        assert!(text.contains("\"format\": \"quakeneko.events\""));
        assert!(text.contains("\"erh_km\": null"));
        let back = event_from_json(&text).unwrap();
        same(&e, &back);
        assert!(back.origin.as_ref().unwrap().erh_km.is_nan());
        assert!(back.origin.as_ref().unwrap().erz_km.is_nan());
        assert_eq!(back.picks[0].time, e.picks[0].time, "times exact");
        assert_eq!(back.picks[1].probability, Some(0.61));
        assert_eq!(back.picks[1].source, PickSource::Ml("auto".into()));
        // many events
        let two = events_to_json(&[e.clone(), Event::default()]).unwrap();
        assert_eq!(events_from_json(&two).unwrap().len(), 2);
        assert!(event_from_json(&two).is_err());
    }

    /// The likelihood's verdict (LLR, magnitude estimate, silent stations)
    /// round-trips, a NaN LLR as null; files written before it (no
    /// `detection`) read back with none, and an event without one writes no
    /// such field.
    #[test]
    fn detection_round_trips_and_old_files_parse() {
        let mut e = sample();
        e.detection = Some(Detection {
            llr: 12.345_678,
            magnitude: Some(3.21),
            silent: vec![
                SilentStation {
                    station: "TW.NACB".into(),
                    pdet: 0.97,
                },
                SilentStation {
                    station: "IU.TATO".into(),
                    pdet: 0.031,
                },
            ],
            plane_wave: None,
        });
        let text = event_to_json(&e).unwrap();
        assert!(text.contains("\"llr\": 12.345678"));
        assert!(text.contains("\"station\": \"TW.NACB\""));
        let back = event_from_json(&text).unwrap();
        assert_eq!(back.detection, e.detection);
        same(&e, &back);
        // Without magnitude or silent stations, those fields are left out.
        e.detection = Some(Detection {
            llr: f64::NAN,
            magnitude: None,
            silent: Vec::new(),
            plane_wave: None,
        });
        let text = event_to_json(&e).unwrap();
        assert!(text.contains("\"llr\": null"));
        assert!(!text.contains("\"silent\"") && !text.contains("\"magnitude\": null"));
        let d = event_from_json(&text).unwrap().detection.unwrap();
        assert!(d.llr.is_nan() && d.magnitude.is_none() && d.silent.is_empty());
        // An old file: no detection.
        e.detection = None;
        let text = event_to_json(&e).unwrap();
        assert!(!text.contains("detection"));
        let mut v: Value = serde_json::from_str(&text).unwrap();
        assert!(v["events"][0].get("detection").is_none());
        v["events"][0]["comment"] = Value::String("written before the likelihood".into());
        assert_eq!(event_from_json(&v.to_string()).unwrap().detection, None);
    }

    /// The W-phase solution and its Mww round-trip; an event without one
    /// writes no such field, and a file without it reads back with none.
    #[test]
    fn wphase_round_trips() {
        let mut e = sample();
        e.magnitudes.push(Magnitude {
            mag_type: MagType::Mww,
            value: 6.76,
            uncertainty: 0.05,
            station_magnitudes: Vec::new(),
        });
        e.wphase = Some(CmtSolution {
            lat: 32.75,
            lon: 130.76,
            depth_km: 12.0,
            shift_s: 9.5,
            mt: [0.1e19, -0.3e19, 0.2e19, 1.1e19, -0.2e19, 0.4e19],
            m0: 1.8e19,
            mw: 6.76,
            dc: 0.93,
            plane1: FocalPlane {
                strike: 226.0,
                dip: 84.0,
                rake: -142.0,
            },
            plane2: FocalPlane {
                strike: 131.0,
                dip: 52.0,
                rake: -8.0,
            },
            vr: 0.9,
            n_sta: 25,
            n_comp: 25,
            gap_deg: 60.0,
            band_lo: 0.001,
            band_hi: 0.005,
            quality: 'A',
            fits: Vec::new(),
        });
        let text = event_to_json(&e).unwrap();
        assert!(text.contains("\"wphase\""));
        assert!(text.contains("\"mag_type\": \"Mww\""));
        let back = event_from_json(&text).unwrap();
        assert_eq!(back.wphase, e.wphase);
        same(&e, &back);
        e.wphase = None;
        let text = event_to_json(&e).unwrap();
        assert!(!text.contains("\"wphase\""));
        assert_eq!(event_from_json(&text).unwrap().wphase, None);
    }

    #[test]
    fn bare_forms_and_rejections() {
        let e = sample();
        let bare = serde_json::to_string(&e).unwrap();
        same(&event_from_json(&bare).unwrap(), &e);
        let arr = serde_json::to_string(&vec![Event::default()]).unwrap();
        assert_eq!(events_from_json(&arr).unwrap().len(), 1);
        // "NaN"/"Infinity" strings are read too
        let mut v: Value = serde_json::from_str(&bare).unwrap();
        v["origin"]["rms"] = Value::String("NaN".into());
        assert!(
            event_from_json(&v.to_string())
                .unwrap()
                .origin
                .unwrap()
                .rms
                .is_nan()
        );
        for bad in [
            r#"{"format":"other","version":1,"events":[]}"#,
            r#"{"format":"quakeneko.events","version":99,"events":[]}"#,
            r#"{"format":"quakeneko.events","events":[]}"#,
            r#"{"format":"quakeneko.events","version":1,"events":[{"picks":[{"phase":"X"}]}]}"#,
            r#"{"format":"quakeneko.events","version":1,"events":[{"picks":3}]}"#,
            r#"42"#,
            r#"not json"#,
        ] {
            assert!(events_from_json(bad).is_err(), "{bad}");
        }
        assert!(
            event_from_json(r#"{"format":"quakeneko.events","version":1,"events":[]}"#).is_err()
        );
    }

    #[test]
    fn files() {
        let dir = std::env::temp_dir().join(format!("qnp-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("e.json");
        save_events(&p, &[sample()]).unwrap();
        same(&load_events(&p).unwrap()[0], &sample());
        assert!(load_events(dir.join("missing.json")).is_err());
        assert!(save_events(dir.join("no/such/dir.json"), &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
