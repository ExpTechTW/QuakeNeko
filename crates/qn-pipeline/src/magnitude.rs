//! Magnitudes of a located event: `qn_magnitude::compute_all` /
//! `compute_report` (gdms-eq's `pipeline.measure`) fed from the pipeline's
//! types, plus helpers to give station metadata the responses it needs.
//!
//! Responses: `qn_magnitude` reads each channel's overall sensitivity and
//! input units from the stations' [`ChannelInfo`](qn_core::ChannelInfo)s.
//! StationXML (qn-net) fills them; for SEED RESP files attach them with
//! [`crate::resp::attach_responses`] (or [`with_responses`] here).

use qn_core::traveltime::TravelTimeModel;
use qn_core::{CmtSolution, Event, Hypocenter, Magnitude, Station, Trace};
pub use qn_magnitude::MagnitudeDiagnostic;
use qn_magnitude::{GfStore, MagnitudeConfig, MagnitudeInput, MagnitudeReport};

use crate::resp::RespSet;

/// Filters out traces that failed basic waveform QC (per-channel or when all
/// vertical channels on a station fail).
fn qc_clean_traces(traces: &[Trace]) -> Vec<Trace> {
    let bad_sta = crate::qc::scan_station_qc(traces);
    let bad_ch = crate::qc::scan_channel_qc(traces);
    if bad_sta.is_empty() && bad_ch.is_empty() {
        return traces.to_vec();
    }
    traces
        .iter()
        .filter(|tr| !bad_sta.contains_key(&tr.nslc.station_id()) && !bad_ch.contains_key(&tr.nslc))
        .cloned()
        .collect()
}

/// The other events' hypocentres, for the measurement windows: each window
/// ends 1 s before the next event (within two minutes) reaches the station.
pub fn other_hypocenters<'a>(
    event: &Event,
    events: impl IntoIterator<Item = &'a Event>,
) -> Vec<Hypocenter> {
    let own = event.origin.as_ref().map(|o| o.hypo);
    events
        .into_iter()
        .filter_map(|e| e.origin.as_ref().map(|o| o.hypo))
        .filter(|h| Some(*h) != own)
        .collect()
}

/// Every magnitude's detailed result for `event` (which must have an
/// origin; without one the report is empty). `traces` are raw counts;
/// `stations` carry coordinates and responses; `model` predicts the P and S
/// windows (`None`: from the picks and a straight-ray 6 km/s model);
/// `others` are the other located events' hypocentres.
///
/// Stations failing basic waveform QC are excluded automatically before
/// measurement.
pub fn magnitude_report(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
) -> MagnitudeReport {
    let clean = qc_clean_traces(traces);
    let input = MagnitudeInput {
        event,
        stations,
        traces: &clean,
        travel_times: model,
        later_events: others,
    };
    qn_magnitude::compute_report(&input, cfg)
}

/// The network magnitudes that could be determined (ML, ML*, Mw, Mpd, Md, in
/// that order), as [`magnitude_report`] measures them.
pub fn compute_magnitudes(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
) -> Vec<Magnitude> {
    magnitude_report(event, stations, traces, model, others, cfg).magnitudes()
}

/// Computes every configured magnitude plus optional CMT (`Mw*`) when a
/// Green's-function store is provided, returning `(magnitudes, cmt)`.
pub fn compute_magnitudes_with_cmt(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
    gf_store: Option<&GfStore>,
) -> (Vec<Magnitude>, Option<CmtSolution>) {
    let (mags, _, cmt) =
        compute_magnitudes_full(event, stations, traces, model, others, cfg, gf_store);
    (mags, cmt)
}

/// Computes every configured magnitude, diagnostics for any magnitude that
/// could not be determined, and optional CMT (`Mw*`), automatically excluding
/// stations that fail basic waveform QC.
pub fn compute_magnitudes_full(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
    gf_store: Option<&GfStore>,
) -> (
    Vec<Magnitude>,
    Vec<MagnitudeDiagnostic>,
    Option<CmtSolution>,
) {
    let clean = qc_clean_traces(traces);
    let input = MagnitudeInput {
        event,
        stations,
        traces: &clean,
        travel_times: model,
        later_events: others,
    };
    let report = qn_magnitude::compute_report_with_cmt(&input, cfg, gf_store);
    let diagnostics = report.diagnostics(cfg, gf_store.is_some(), !clean.is_empty());
    let cmt = report.cmt_solution();
    (report.magnitudes(), diagnostics, cmt)
}

/// Copies of `stations` with their RESP epochs attached.
pub fn with_responses(stations: &[Station], resp: &RespSet) -> Vec<Station> {
    let mut v = stations.to_vec();
    crate::resp::attach_responses(&mut v, resp);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{ChannelInfo, MagType, Nslc, Origin, Phase, Pick, ResponseUnits};

    fn ev(t: f64, lat: f64) -> Event {
        Event {
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: t,
                    lat,
                    lon: 121.0,
                    depth_km: 10.0,
                },
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn others_exclude_self_and_unlocated() {
        let a = ev(100.0, 23.0);
        let b = ev(150.0, 24.0);
        let c = Event::default();
        let o = other_hypocenters(&a, [&a, &b, &c]);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].lat, 24.0);
        assert_eq!(other_hypocenters(&c, [&a]).len(), 1);
    }

    /// A synthetic Wood-Anderson-sized S burst on both horizontals of three
    /// stations gives an ML; without an origin, nothing.
    #[test]
    fn ml_from_synthetic_records() {
        let t0 = 1_000_000.0;
        let mut e = ev(t0, 23.5);
        let mut stations = Vec::new();
        let mut traces = Vec::new();
        for (k, lon) in [121.1, 121.2, 121.3].iter().enumerate() {
            let sta = format!("S{k}");
            let mut st = Station::new("TW", &sta, 23.5, *lon, 0.0);
            for cha in ["HHZ", "HHN", "HHE"] {
                st.channels.push(ChannelInfo {
                    cha: cha.into(),
                    rate: 100.0,
                    sensitivity: Some(1e9),
                    units: ResponseUnits::Velocity,
                    ..Default::default()
                });
                let d = qn_core::geo::distance_km(23.5, 121.0, 23.5, *lon);
                let ts = d.hypot(10.0) / 3.5;
                let data: Vec<f32> = (0..12000)
                    .map(|i| {
                        let t = i as f64 / 100.0 - 20.0;
                        let noise = ((i * 7919 % 101) as f32 - 50.0) * 0.5;
                        let s = if t > ts && t < ts + 5.0 {
                            2e5 * (2.0 * std::f64::consts::PI * 3.0 * (t - ts)).sin()
                        } else {
                            0.0
                        };
                        noise + s as f32
                    })
                    .collect();
                traces.push(Trace::new(
                    Nslc::new("TW", &sta, "", cha),
                    t0 - 20.0,
                    100.0,
                    data,
                ));
            }
            e.picks.push(Pick::manual(
                Nslc::new("TW", &sta, "", "HHZ"),
                Phase::P,
                t0 + 2.0,
            ));
            stations.push(st);
        }
        let cfg = MagnitudeConfig {
            mw: None,
            mpd: None,
            md: None,
            ..MagnitudeConfig::default()
        };
        let mags = compute_magnitudes(&e, &stations, &traces, None, &[], &cfg);
        let ml = mags
            .iter()
            .find(|m| m.mag_type == MagType::ML)
            .expect("ML computed");
        assert!(ml.value.is_finite());
        assert_eq!(ml.n_used(), 3);
        assert!(mags.iter().any(|m| m.mag_type == MagType::MlStar));
        let rep = magnitude_report(&e, &stations, &traces, None, &[], &cfg);
        assert_eq!(rep.ml.as_ref().unwrap().n, 3);
        assert!(
            compute_magnitudes(&Event::default(), &stations, &traces, None, &[], &cfg).is_empty()
        );
        let none = with_responses(&stations, &RespSet::new());
        assert_eq!(none, stations);
    }
}
