//! What the waveform measurements read: three-component instruments with
//! their traces (raw counts) and scalar responses, grouped the way gdms-eq's
//! archive groups streams, and the record cut its `Read3C` makes.

use qn_core::{
    ChannelInfo, Epoch, Nslc, Paz, ResponseUnits, Station, StationId, Trace, TraceBuffer,
};
use qn_dsp::GroundMotion;
use std::collections::BTreeMap;

/// A channel's response as the magnitudes use it: the overall sensitivity
/// (counts per input unit) — the magnitude bands sit inside every sensor's
/// flat passband, as gdms-eq's `resp` package argues — and the input units.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelResponse {
    /// Counts per input unit.
    pub sensitivity: f64,
    /// The input units (velocity or acceleration are measurable).
    pub units: ResponseUnits,
    /// The poles and zeros, when known (not used by the gdms-eq ports).
    pub paz: Option<Paz>,
}

impl ChannelResponse {
    /// From station metadata: the channel's overall sensitivity and units,
    /// else its PAZ's. `None` without a finite, non-zero sensitivity.
    pub fn from_channel(ch: &ChannelInfo) -> Option<Self> {
        let (sensitivity, units) = match (ch.sensitivity, &ch.paz) {
            (Some(s), _) => (s, ch.units.clone()),
            (None, Some(p)) => (p.sensitivity, p.input_units.clone()),
            (None, None) => return None,
        };
        (sensitivity.is_finite() && sensitivity != 0.0).then(|| Self {
            sensitivity,
            units,
            paz: ch.paz.clone(),
        })
    }

    /// Velocity or acceleration (gdms-eq `Epoch.Velocity`/`Acceleration`);
    /// otherwise the gdms-eq reason `RESP input unit …`.
    pub fn motion(&self) -> Result<GroundMotion, String> {
        match &self.units {
            ResponseUnits::Velocity => Ok(GroundMotion::Velocity),
            ResponseUnits::Acceleration => Ok(GroundMotion::Acceleration),
            ResponseUnits::Displacement => Err("RESP input unit M".into()),
            ResponseUnits::Other(s) => Err(format!("RESP input unit {s}")),
        }
    }
}

/// One component's record (raw counts; `NaN` marks gaps) and response.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// The record.
    pub trace: Trace,
    /// `None`: no response for the event time (gdms-eq "no RESP epoch").
    pub response: Option<ChannelResponse>,
}

/// A three-component instrument at a station (gdms-eq `wave.Instrument`).
#[derive(Clone, Debug, PartialEq)]
pub struct Instrument3C {
    /// gdms-eq's id `STA.LOC.BAND` (e.g. `HWA.00.HH`), used in skip reasons.
    pub id: String,
    /// A borehole sensor (its readings get the borehole correction).
    pub borehole: bool,
    /// Vertical.
    pub z: Option<Component>,
    /// North (or 1).
    pub n: Option<Component>,
    /// East (or 2).
    pub e: Option<Component>,
}

impl Instrument3C {
    /// The band and instrument code, e.g. `HH` (the id's last part).
    pub fn band(&self) -> &str {
        self.id.rsplit('.').next().unwrap_or("")
    }
}

/// The samples of `tr` with `from <= t < to` — gdms-eq `Read3C`'s cut (with
/// a 0.001-sample tolerance for the rounding of epoch seconds). An empty
/// trace starting at `from` when nothing falls inside.
pub fn cut(tr: &Trace, from: Epoch, to: Epoch) -> Trace {
    let n = tr.data.len();
    let idx = |t: Epoch| -> usize {
        let v = ((t - tr.start) * tr.rate - 1e-3).ceil();
        if v.is_nan() {
            0
        } else {
            v.clamp(0.0, n as f64) as usize
        }
    };
    let (i0, i1) = (idx(from), idx(to));
    if i1 <= i0 || !tr.rate.is_finite() || tr.rate <= 0.0 {
        return Trace::new(tr.nslc.clone(), from, tr.rate, vec![]);
    }
    Trace::new(
        tr.nslc.clone(),
        tr.start + i0 as f64 / tr.rate,
        tr.rate,
        tr.data.read(i0..i1).into_owned(),
    )
}

/// The skip reason of a record that starts too late to hold the `need_s`
/// seconds before P a measurement reads — a triggered record:
/// `record starts 8.0 s before P (needs 22 s)`, or `record starts 3.0 s
/// after P (needs 22 s)`. [`crate::compute`]'s diagnostics read
/// `record starts` as `record_starts_late`.
pub(crate) fn starts_late(tp: Epoch, start: Epoch, need_s: f64) -> String {
    let lead = tp - start;
    if lead < 0.0 {
        format!("record starts {:.1} s after P (needs {need_s} s)", -lead)
    } else {
        format!("record starts {lead:.1} s before P (needs {need_s} s)")
    }
}

/// The skip reason of a record that ends before the signal window a
/// measurement reads; the diagnostics read `record ends` as
/// `record_ends_early`.
pub(crate) const ENDS_EARLY: &str = "record ends before the signal window";

/// The number of runs of finite samples (gdms-eq's segment count after a read).
pub(crate) fn finite_runs(x: &[f32]) -> usize {
    qn_core::trace::finite_runs(x).count()
}

/// Counts `x` over `sensitivity` (counts per ground unit); `clipped` when one
/// reaches `clip`.
pub(crate) fn ground_units(x: &[f32], sensitivity: f64, clip: f64) -> Result<Vec<f64>, String> {
    let mut out = Vec::with_capacity(x.len());
    for &v in x {
        let v = f64::from(v);
        if v.abs() >= clip {
            return Err("clipped".into());
        }
        out.push(v / sensitivity);
    }
    Ok(out)
}

/// Whether `station`, `km` away, lies beyond `limit_km`; notes it in `skipped`.
pub(crate) fn beyond(
    station: &StationId,
    km: f64,
    limit_km: f64,
    skipped: &mut Vec<String>,
) -> bool {
    let far = km > limit_km;
    if far {
        skipped.push(format!("{station}: beyond {limit_km:.0} km"));
    }
    far
}

/// The first reading `measure` takes of a site's `instruments`; without one,
/// why each gave none goes to `skipped` (`ID: reason`).
pub(crate) fn first_reading<T>(
    instruments: &[Instrument3C],
    skipped: &mut Vec<String>,
    mut measure: impl FnMut(&Instrument3C) -> Result<T, String>,
) -> Option<T> {
    let mut why = Vec::new();
    for inst in instruments {
        match measure(inst) {
            Ok(reading) => return Some(reading),
            Err(reason) => why.push(format!("{}: {reason}", inst.id)),
        }
    }
    skipped.extend(why);
    None
}

/// `int(seconds · fs)` of gdms-eq (truncation toward zero).
pub(crate) fn index_of(t: Epoch, start: Epoch, fs: f64) -> isize {
    ((t - start) * fs) as isize
}

/// The peak |x| over `[a, b)` clamped to `x` (0 when empty).
pub(crate) fn peak_abs(x: &[f64], a: isize, b: isize) -> f64 {
    let a = a.max(0) as usize;
    let b = (b.max(0) as usize).min(x.len());
    if a >= b {
        return 0.0;
    }
    x[a..b].iter().fold(0.0f64, |m, v| m.max(v.abs()))
}

/// Seismometer (velocity) and accelerometer band codes gdms-eq's archive
/// groups (`HH BH EH SH`, `HN HL HG`).
pub const BANDS: [&str; 7] = ["HH", "BH", "EH", "SH", "HN", "HL", "HG"];

/// Groups `traces` into three-component instruments per station, as gdms-eq's
/// `Archive.Instruments` does: channels of the bands in [`BANDS`], component
/// `Z`, `N`/`1`, `E`/`2`; several traces of one channel are merged (gaps
/// become `NaN`). Responses come from `stations` at time `t`; a location
/// code in `borehole_locations` marks a borehole sensor. Within a station,
/// surface instruments come first, then by id. Traces of unknown stations
/// are ignored.
pub fn group_instruments(
    stations: &[Station],
    traces: &[Trace],
    t: Epoch,
    borehole_locations: &[String],
) -> BTreeMap<StationId, Vec<Instrument3C>> {
    group_channels(stations, traces, t, borehole_locations, |nslc| {
        BANDS.contains(&&nslc.cha[..2])
    })
}

/// [`group_instruments`] over the channels `accept` takes (any band code;
/// three-character channel codes only), so a caller can group bands or
/// components [`BANDS`] leaves out — the teleseismic magnitudes' vertical
/// long-period channels — without merging traces it will not read.
pub(crate) fn group_channels(
    stations: &[Station],
    traces: &[Trace],
    t: Epoch,
    borehole_locations: &[String],
    accept: impl Fn(&Nslc) -> bool,
) -> BTreeMap<StationId, Vec<Instrument3C>> {
    let mut buffers: BTreeMap<Nslc, TraceBuffer> = BTreeMap::new();
    for tr in traces
        .iter()
        .filter(|tr| tr.nslc.cha.len() == 3 && tr.nslc.cha.is_ascii() && !tr.is_empty())
        .filter(|tr| accept(&tr.nslc))
    {
        buffers
            .entry(tr.nslc.clone())
            .or_insert_with(|| TraceBuffer::new(None))
            .insert(tr.clone());
    }
    let mut groups: BTreeMap<(StationId, String, String), Instrument3C> = BTreeMap::new();
    for (nslc, buf) in buffers {
        let band = &nslc.cha[..2];
        let sid = nslc.station_id();
        let Some(station) = stations.iter().find(|s| s.id == sid) else {
            continue;
        };
        let merged = match buf.segments() {
            [_] => match buf.into_segments().pop() {
                Some(one) => one,
                None => continue,
            },
            segs => match (buf.start(), segs.iter().map(Trace::end).reduce(f64::max)) {
                (Some(a), Some(b)) => match buf.contiguous(a, b) {
                    Some(tr) => tr,
                    None => continue,
                },
                _ => continue,
            },
        };
        let response = station
            .channel(&nslc, Some(t))
            .and_then(ChannelResponse::from_channel);
        let comp = Component {
            trace: merged,
            response,
        };
        let key = (sid.clone(), nslc.loc.clone(), band.to_string());
        let inst = groups.entry(key).or_insert_with(|| Instrument3C {
            id: format!("{}.{}.{}", nslc.sta, nslc.loc, band),
            borehole: borehole_locations.contains(&nslc.loc),
            z: None,
            n: None,
            e: None,
        });
        match nslc.cha.as_bytes()[2] {
            b'Z' => inst.z = Some(comp),
            b'N' | b'1' => inst.n = Some(comp),
            b'E' | b'2' => inst.e = Some(comp),
            _ => {}
        }
    }
    let mut out: BTreeMap<StationId, Vec<Instrument3C>> = BTreeMap::new();
    for ((sid, _, _), inst) in groups {
        out.entry(sid).or_default().push(inst);
    }
    for list in out.values_mut() {
        list.sort_by(|a, b| a.borehole.cmp(&b.borehole).then(a.id.cmp(&b.id)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(cha: &str, loc: &str, start: f64, n: usize) -> Trace {
        Trace::new(Nslc::new("TW", "AAA", loc, cha), start, 100.0, vec![1.0; n])
    }

    #[test]
    fn cut_is_half_open() {
        let t = Trace::new(
            Nslc::new("TW", "AAA", "", "HHZ"),
            10.0,
            10.0,
            (0..100).map(|i| i as f32).collect(),
        );
        let c = cut(&t, 10.15, 10.5);
        assert_eq!(c.data, vec![2.0, 3.0, 4.0]);
        assert!((c.start - 10.2).abs() < 1e-12);
        assert_eq!(cut(&t, 0.0, 10.05).data, vec![0.0]);
        assert_eq!(cut(&t, 20.0, 30.0).data.len(), 0);
        assert_eq!(cut(&t, 5.0, 100.0).data.len(), 100);
        assert_eq!(cut(&t, f64::NAN, 10.3).data.len(), 3);
    }

    #[test]
    fn coverage_reasons() {
        assert_eq!(
            starts_late(100.0, 92.0, 22.0),
            "record starts 8.0 s before P (needs 22 s)"
        );
        assert_eq!(
            starts_late(100.0, 103.0, 2.5),
            "record starts 3.0 s after P (needs 2.5 s)"
        );
        assert!(ENDS_EARLY.starts_with("record ends"));
    }

    /// A channel is measured with the response in force at the event, never
    /// with that of an instrument before or after it.
    #[test]
    fn a_response_of_another_time_is_not_used() {
        let mut st = Station::new("TW", "AAA", 24.0, 121.0, 0.0);
        st.channels.push(ChannelInfo {
            cha: "HHZ".into(),
            start: Some(100.0),
            end: Some(200.0),
            sensitivity: Some(1e9),
            ..Default::default()
        });
        let used = |t: f64| {
            let traces = [tr("HHZ", "", t, 100)];
            let stations = std::slice::from_ref(&st);
            let groups = group_channels(stations, &traces, t, &[], |_| true);
            let z = groups[&st.id][0].z.as_ref().unwrap();
            z.response.is_some()
        };
        assert!(used(150.0));
        assert!(!used(50.0));
        assert!(!used(200.0));
    }

    #[test]
    fn helpers() {
        assert_eq!(finite_runs(&[1.0, f32::NAN, 2.0, 3.0]), 2);
        assert_eq!(finite_runs(&[f32::NAN]), 0);
        assert_eq!(finite_runs(&[1.0, 2.0]), 1);
        assert_eq!(index_of(10.26, 10.0, 10.0), 2);
        assert_eq!(index_of(9.95, 10.0, 10.0), 0);
        assert_eq!(peak_abs(&[1.0, -3.0, 2.0], 0, 10), 3.0);
        assert_eq!(peak_abs(&[1.0, -3.0, 2.0], 2, 1), 0.0);
        assert_eq!(peak_abs(&[1.0, -3.0, 2.0], -5, 1), 1.0);
    }

    #[test]
    fn responses() {
        let mut ch = ChannelInfo {
            sensitivity: Some(1e9),
            units: ResponseUnits::Velocity,
            ..Default::default()
        };
        let r = ChannelResponse::from_channel(&ch).unwrap();
        assert_eq!(r.motion().unwrap(), GroundMotion::Velocity);
        ch.sensitivity = Some(0.0);
        assert!(ChannelResponse::from_channel(&ch).is_none());
        ch.sensitivity = None;
        assert!(ChannelResponse::from_channel(&ch).is_none());
        let acc = ChannelResponse {
            sensitivity: 1.0,
            units: ResponseUnits::Acceleration,
            paz: None,
        };
        assert_eq!(acc.motion().unwrap(), GroundMotion::Acceleration);
        let d = ChannelResponse {
            units: ResponseUnits::Displacement,
            ..acc.clone()
        };
        assert_eq!(d.motion().unwrap_err(), "RESP input unit M");
        let o = ChannelResponse {
            units: ResponseUnits::Other("PA".into()),
            ..acc
        };
        assert_eq!(o.motion().unwrap_err(), "RESP input unit PA");
    }

    #[test]
    fn grouping() {
        let mut st = Station::new("TW", "AAA", 23.0, 121.0, 100.0);
        for (loc, cha) in [
            ("00", "HHZ"),
            ("00", "HHN"),
            ("00", "HHE"),
            ("10", "HNZ"),
            ("10", "HN1"),
            ("10", "HN2"),
        ] {
            st.channels.push(ChannelInfo {
                loc: loc.into(),
                cha: cha.into(),
                rate: 100.0,
                sensitivity: Some(1e9),
                ..Default::default()
            });
        }
        let traces = vec![
            tr("HHZ", "00", 0.0, 100),
            tr("HHN", "00", 0.0, 100),
            tr("HHE", "00", 0.0, 50),
            tr("HHE", "00", 0.6, 40), // a gap 0.5–0.6 s
            tr("HNZ", "10", 0.0, 100),
            tr("HN1", "10", 0.0, 100),
            tr("HN2", "10", 0.0, 100),
            tr("LHZ", "00", 0.0, 100), // other band
            Trace::new(Nslc::new("TW", "ZZZ", "", "HHZ"), 0.0, 100.0, vec![1.0]), // unknown station
        ];
        let g = group_instruments(&[st], &traces, 1.0, &["00".to_string()]);
        assert_eq!(g.len(), 1);
        let list = &g[&StationId::new("TW", "AAA")];
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "AAA.10.HN"); // surface first
        assert!(!list[0].borehole && list[1].borehole);
        assert_eq!(list[1].band(), "HH");
        let e = &list[1].e.as_ref().unwrap().trace;
        assert_eq!(e.len(), 100);
        assert_eq!(finite_runs(&e.data), 2);
        assert!(list[0].n.is_some() && list[0].e.is_some() && list[0].z.is_some());
        assert!(list[0].z.as_ref().unwrap().response.is_some());
    }
}
