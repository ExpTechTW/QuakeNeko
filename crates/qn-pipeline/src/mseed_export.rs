//! miniSEED export of an event's (or any) time window, via `qn-mseed`.

use std::collections::HashSet;

use qn_core::{Epoch, Event, StationId, Trace, TraceBuffer};
use qn_mseed::Encoding;
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};

/// How to write the records.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MseedOptions {
    /// Sample encoding. Default Steim-2 (raw counts round to integers;
    /// processed, non-integer data want `Float32`).
    #[serde(with = "encoding_name")]
    pub encoding: Encoding,
    /// Record length, bytes (a power of two, 256–65536). Default 4096.
    pub record_len: usize,
}

impl Default for MseedOptions {
    fn default() -> Self {
        Self {
            encoding: Encoding::Steim2,
            record_len: 4096,
        }
    }
}

mod encoding_name {
    use qn_mseed::Encoding;
    use serde::{Deserialize, Deserializer, Serializer};

    const ALL: [(Encoding, &str); 6] = [
        (Encoding::Steim1, "steim1"),
        (Encoding::Steim2, "steim2"),
        (Encoding::Int16, "int16"),
        (Encoding::Int32, "int32"),
        (Encoding::Float32, "float32"),
        (Encoding::Float64, "float64"),
    ];

    pub fn serialize<S: Serializer>(e: &Encoding, s: S) -> Result<S::Ok, S::Error> {
        let name = ALL
            .iter()
            .find(|(x, _)| x == e)
            .map_or("steim2", |(_, n)| *n);
        s.serialize_str(name)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Encoding, D::Error> {
        let name = String::deserialize(d)?;
        ALL.iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(&name))
            .map(|(e, _)| *e)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown encoding {name:?}")))
    }
}

/// The window around an event: from `pre_s` before its origin time (or
/// first pick) to `post_s` after its last pick (or origin time). `None`
/// without an origin or picks with finite times.
pub fn event_window(event: &Event, pre_s: f64, post_s: f64) -> Option<(Epoch, Epoch)> {
    let times = event.picks.iter().map(|p| p.time).filter(|t| t.is_finite());
    let (first, last) = times.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| {
        (a.min(t), b.max(t))
    });
    let origin = event
        .origin
        .as_ref()
        .map(|o| o.hypo.time)
        .filter(|t| t.is_finite());
    let start = origin.map_or(first, |o| o.min(first));
    let end = if last.is_finite() {
        last
    } else {
        origin.unwrap_or(f64::NEG_INFINITY)
    };
    (start.is_finite() && end.is_finite()).then(|| (start - pre_s.max(0.0), end + post_s.max(0.0)))
}

/// Encodes `traces` cut to `window` (`None`: whole), merging segments of
/// one channel and leaving gaps (and NaN samples) out, channels in sorted
/// order. Errors when the encoding cannot hold a sample (e.g. beyond the
/// integer range) or the record length is invalid; an empty result when
/// nothing falls in the window.
pub fn export_mseed(
    traces: &[Trace],
    window: Option<(Epoch, Epoch)>,
    opts: &MseedOptions,
) -> Result<Vec<u8>> {
    if let Some((a, b)) = window
        && !(a.is_finite() && b.is_finite() && b >= a)
    {
        return Err(PipelineError::InvalidInput(format!("window [{a}, {b}]")));
    }
    let mut bufs: std::collections::BTreeMap<_, TraceBuffer> = std::collections::BTreeMap::new();
    for t in traces {
        bufs.entry(t.nslc.clone())
            .or_insert_with(|| TraceBuffer::new(None))
            .insert(t.clone());
    }
    let mut out: Vec<Trace> = Vec::new();
    for b in bufs.values() {
        for seg in b.segments() {
            let piece = match window {
                Some((a, z)) => seg.slice(a, z),
                None => Some(seg.clone()),
            };
            out.extend(piece);
        }
    }
    Ok(qn_mseed::write_traces(
        &out,
        opts.encoding,
        opts.record_len,
    )?)
}

/// The event's window ([`event_window`]) of `traces` as miniSEED; with
/// `picked_only`, only the stations the event has picks on. Errors when the
/// event has no window.
pub fn export_event_mseed(
    event: &Event,
    traces: &[Trace],
    pre_s: f64,
    post_s: f64,
    picked_only: bool,
    opts: &MseedOptions,
) -> Result<Vec<u8>> {
    let w = event_window(event, pre_s, post_s)
        .ok_or_else(|| PipelineError::InvalidInput("event has no origin or picks".into()))?;
    let sel: HashSet<StationId> = event.picks.iter().map(|p| p.nslc.station_id()).collect();
    let chosen: Vec<Trace> = traces
        .iter()
        .filter(|t| !picked_only || sel.contains(&t.nslc.station_id()))
        .cloned()
        .collect();
    export_mseed(&chosen, Some(w), opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Hypocenter, Nslc, Origin, Phase, Pick};

    fn tr(sta: &str, start: f64, n: usize) -> Trace {
        Trace::new(
            Nslc::new("TW", sta, "", "HHZ"),
            start,
            100.0,
            (0..n).map(|i| ((i * 37) % 2001) as f32 - 1000.0).collect(),
        )
    }

    #[test]
    fn window_from_origin_and_picks() {
        let mut e = Event::default();
        assert!(event_window(&e, 10.0, 10.0).is_none());
        e.picks.push(Pick::manual(
            Nslc::new("TW", "A", "", "HHZ"),
            Phase::P,
            105.0,
        ));
        e.picks.push(Pick::manual(
            Nslc::new("TW", "A", "", "HHN"),
            Phase::S,
            112.0,
        ));
        assert_eq!(event_window(&e, 10.0, 20.0), Some((95.0, 132.0)));
        e.origin = Some(Origin {
            hypo: Hypocenter {
                time: 100.0,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(event_window(&e, 10.0, 20.0), Some((90.0, 132.0)));
        e.picks.clear();
        assert_eq!(event_window(&e, 5.0, -3.0), Some((95.0, 100.0)));
    }

    #[test]
    fn round_trip_cut_and_select() {
        let traces = vec![tr("A", 0.0, 3000), tr("A", 30.0, 1000), tr("B", 0.0, 4000)];
        let bytes = export_mseed(&traces, Some((10.0, 35.0)), &MseedOptions::default()).unwrap();
        let back = qn_mseed::read_traces(&bytes).unwrap();
        assert_eq!(back.len(), 2, "A merged into one segment, B");
        assert_eq!(back[0].nslc.sta, "A");
        assert!((back[0].start - 10.0).abs() < 1e-6);
        assert_eq!(back[0].len(), 2501);
        assert_eq!(back[0].data[0], traces[0].data[1000]);
        let whole = export_mseed(&traces, None, &MseedOptions::default()).unwrap();
        assert_eq!(qn_mseed::read_traces(&whole).unwrap()[1].len(), 4000);
        assert!(
            export_mseed(&traces, Some((100.0, 200.0)), &MseedOptions::default())
                .unwrap()
                .is_empty()
        );
        assert!(export_mseed(&traces, Some((5.0, 1.0)), &MseedOptions::default()).is_err());
        let bad = MseedOptions {
            record_len: 100,
            ..Default::default()
        };
        assert!(export_mseed(&traces, None, &bad).is_err());
        let mut big = tr("C", 0.0, 10);
        big.data[3] = 1e12;
        assert!(export_mseed(&[big.clone()], None, &MseedOptions::default()).is_err());
        let f = MseedOptions {
            encoding: Encoding::Float32,
            record_len: 512,
        };
        assert_eq!(
            qn_mseed::read_traces(&export_mseed(&[big], None, &f).unwrap()).unwrap()[0].data[3],
            1e12
        );

        let mut e = Event::default();
        e.picks.push(Pick::manual(
            Nslc::new("TW", "B", "", "HHZ"),
            Phase::P,
            20.0,
        ));
        let b = export_event_mseed(&e, &traces, 5.0, 5.0, true, &MseedOptions::default()).unwrap();
        let back = qn_mseed::read_traces(&b).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].nslc.sta, "B");
        assert_eq!(back[0].len(), 1001);
        let all =
            export_event_mseed(&e, &traces, 5.0, 5.0, false, &MseedOptions::default()).unwrap();
        assert_eq!(qn_mseed::read_traces(&all).unwrap().len(), 2);
        assert!(
            export_event_mseed(
                &Event::default(),
                &traces,
                1.0,
                1.0,
                false,
                &MseedOptions::default()
            )
            .is_err()
        );
    }

    #[test]
    fn options_serde() {
        let o = MseedOptions::default();
        let s = serde_json::to_string(&o).unwrap();
        assert_eq!(s, r#"{"encoding":"steim2","record_len":4096}"#);
        assert_eq!(serde_json::from_str::<MseedOptions>(&s).unwrap(), o);
        let f: MseedOptions = serde_json::from_str(r#"{"encoding":"Float32"}"#).unwrap();
        assert_eq!(f.encoding, Encoding::Float32);
        assert!(serde_json::from_str::<MseedOptions>(r#"{"encoding":"x"}"#).is_err());
    }
}
