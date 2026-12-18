//! Magnitudes of a located event: `qn_magnitude::compute_report` (gdms-eq's
//! `pipeline.measure`) fed from the pipeline's types.
//!
//! Responses: `qn_magnitude` reads each channel's overall sensitivity and
//! input units from the stations' [`ChannelInfo`](qn_core::ChannelInfo)s.
//! StationXML (qn-net) fills them; for SEED RESP files attach them with
//! [`crate::resp::attach_responses`].

use std::borrow::Cow;

use qn_core::traveltime::TravelTimeModel;
use qn_core::{CmtSolution, Event, Hypocenter, Magnitude, Station, Trace};
pub use qn_magnitude::MagnitudeDiagnostic;
use qn_magnitude::{GfStore, MagnitudeConfig, MagnitudeInput, MagnitudeReport};

/// Filters out traces with a basic waveform QC fault (per-channel or when all
/// vertical channels on a station have one): `traces` themselves when none
/// did. A channel recording a distant earthquake's long-period waves
/// ([`crate::qc::QcIssue::TeleseismicInterference`]) is healthy and still
/// measures. A caller measuring several events on the same traces cleans
/// them once and measures with [`report_of_clean`] / [`magnitudes_of_clean`].
pub(crate) fn qc_clean_traces(traces: &[Trace]) -> Cow<'_, [Trace]> {
    let bad = crate::qc::scan_fault_qc(traces);
    if bad.stations.is_empty() && bad.channels.is_empty() {
        return Cow::Borrowed(traces);
    }
    traces
        .iter()
        .filter(|tr| {
            !bad.stations.contains_key(&tr.nslc.station_id())
                && !bad.channels.contains_key(&tr.nslc)
        })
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
/// Stations with a basic waveform QC fault are excluded automatically
/// before measurement.
pub fn magnitude_report(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
) -> MagnitudeReport {
    report_of_clean(
        event,
        stations,
        &qc_clean_traces(traces),
        model,
        others,
        cfg,
    )
}

/// [`magnitude_report`] on traces already through [`qc_clean_traces`].
pub(crate) fn report_of_clean(
    event: &Event,
    stations: &[Station],
    clean: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
) -> MagnitudeReport {
    let input = MagnitudeInput {
        event,
        stations,
        traces: clean,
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
    magnitudes_of_clean(
        event,
        stations,
        &qc_clean_traces(traces),
        model,
        others,
        cfg,
    )
}

/// [`compute_magnitudes`] on traces already through [`qc_clean_traces`].
pub(crate) fn magnitudes_of_clean(
    event: &Event,
    stations: &[Station],
    clean: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
) -> Vec<Magnitude> {
    report_of_clean(event, stations, clean, model, others, cfg).magnitudes()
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

    /// The traces magnitudes are measured on: all of them when every
    /// channel passes QC; else without the flagged channels and the
    /// stations all of whose (vertical) channels fail, in their order.
    #[test]
    fn qc_clean_traces_drop_flagged_channels_and_stations() {
        let tr = |sta: &str, cha: &str, data: Vec<f32>| {
            Trace::new(Nslc::new("TW", sta, "", cha), 0.0, 100.0, data)
        };
        let wave = |a: f64| -> Vec<f32> {
            (0..6000)
                .map(|i| ((i as f64 * 0.31).sin() * a + (i as f64 * 0.017).cos() * a * 0.3) as f32)
                .collect()
        };
        let healthy = vec![tr("A", "HHZ", wave(900.0)), tr("B", "HHZ", wave(400.0))];
        let clean = qc_clean_traces(&healthy);
        assert!(matches!(clean, Cow::Borrowed(_)), "no copy");
        assert_eq!(&*clean, &healthy[..]);
        let mixed = vec![
            tr("A", "HHZ", wave(900.0)),
            tr("DEAD", "HHZ", vec![5.0; 6000]),
            tr("DEAD", "HHN", wave(300.0)),
            tr("B", "HHN", vec![7.0; 6000]),
            tr("B", "HHZ", wave(400.0)),
        ];
        let clean = qc_clean_traces(&mixed);
        let kept: Vec<String> = clean.iter().map(|t| t.nslc.to_string()).collect();
        assert_eq!(kept, ["TW.A..HHZ", "TW.B..HHZ"]);
        assert_eq!(clean[1], mixed[4]);
    }

    /// A channel recording a distant earthquake's long-period waves still
    /// measures, alone or beside a dead vertical on its station; dead
    /// channels are still dropped.
    #[test]
    fn qc_clean_traces_keep_teleseismic_channels() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/qc/tw_yulb_bhz_teleseismic.mseed");
        let tele = qn_mseed::read_traces(&std::fs::read(&path).unwrap())
            .unwrap()
            .remove(0);
        assert_eq!(
            crate::qc::check_trace_qc(&tele),
            Some(crate::qc::QcIssue::TeleseismicInterference)
        );
        let on = |sta: &str, loc: &str, data: Option<Vec<f32>>| Trace {
            nslc: Nslc::new("TW", sta, loc, "BHZ"),
            data: data.unwrap_or_else(|| tele.data.clone()),
            ..tele.clone()
        };
        let dead = Some(vec![5.0; tele.data.len()]);
        let traces = vec![
            on("YULB", "", None),
            on("MIX", "00", None),
            on("MIX", "10", dead.clone()),
            on("DEAD", "", dead),
        ];
        let clean = qc_clean_traces(&traces);
        let kept: Vec<String> = clean.iter().map(|t| t.nslc.to_string()).collect();
        assert_eq!(kept, ["TW.YULB..BHZ", "TW.MIX.00.BHZ"]);
        let only_tele = vec![on("YULB", "", None)];
        assert!(matches!(qc_clean_traces(&only_tele), Cow::Borrowed(_)));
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
    }
}
