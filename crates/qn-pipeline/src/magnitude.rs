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
pub use qn_magnitude::{BoundReason, MagnitudeDiagnostic, MagnitudeQualifier, SourcePlace};
use qn_magnitude::{GfStore, MagnitudeConfig, MagnitudeInput, MagnitudeReport};

use crate::assoc::AssocConfig;

/// Whether an epicentre lies in the region the Taiwan ML scales (Shin 1993,
/// Guan 2020) were calibrated for: the Taiwan box of the association grid
/// ([`AssocConfig::default`], 21–26.5° N, 118.5–124.5° E), edges included.
/// Outside it ML and ML* are only indicative.
pub fn in_calibration_region(lat: f64, lon: f64) -> bool {
    let b = AssocConfig::default();
    (b.lat_min..=b.lat_max).contains(&lat) && (b.lon_min..=b.lon_max).contains(&lon)
}

/// Where `hypocentre` is, for the region and depth notes: in the Taiwan box
/// ([`in_calibration_region`]) or not, and the hypocentre itself (Mj's
/// region and depth). Unknown: [`SourcePlace::UNKNOWN`] (no notes).
pub fn source_place(hypocentre: Option<&Hypocenter>) -> SourcePlace {
    hypocentre.map_or(SourcePlace::UNKNOWN, |h| SourcePlace {
        in_taiwan: in_calibration_region(h.lat, h.lon),
        hypocentre: Some(*h),
    })
}

/// The flags of `magnitudes` that can be told from their values alone
/// ([`qn_magnitude::qualify_value`]): for magnitudes whose measurements are
/// gone (read from a file, or from the monitor). `hypocentre` decides the
/// region and depth notes ([`source_place`]; none without one). Flagged
/// magnitudes only.
pub fn value_qualifiers(
    magnitudes: &[Magnitude],
    hypocentre: Option<&Hypocenter>,
    cfg: &MagnitudeConfig,
) -> Vec<MagnitudeQualifier> {
    let place = source_place(hypocentre);
    magnitudes
        .iter()
        .map(|m| qn_magnitude::qualify_value(m.mag_type, m.value, cfg, &place))
        .filter(MagnitudeQualifier::is_flagged)
        .collect()
}

/// What [`compute_magnitudes_full`] measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MagnitudeOutcome {
    /// The network magnitudes that could be determined.
    pub magnitudes: Vec<Magnitude>,
    /// Why each configured magnitude that is missing is missing.
    pub diagnostics: Vec<MagnitudeDiagnostic>,
    /// The saturation and region flags of `magnitudes` (flagged ones only;
    /// [`MagnitudeReport::qualifiers`]).
    pub qualifiers: Vec<MagnitudeQualifier>,
    /// The CMT solution, when `Mw*` succeeded.
    pub cmt: Option<CmtSolution>,
}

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
/// could not be determined, their saturation and region flags (the region
/// from the event's epicentre, [`in_calibration_region`]), and optional CMT
/// (`Mw*`), automatically excluding stations that fail basic waveform QC.
pub fn compute_magnitudes_full(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
    gf_store: Option<&GfStore>,
) -> MagnitudeOutcome {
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
    let in_region = event
        .origin
        .as_ref()
        .is_none_or(|o| in_calibration_region(o.hypo.lat, o.hypo.lon));
    MagnitudeOutcome {
        magnitudes: report.magnitudes(),
        diagnostics,
        qualifiers: report.qualifiers(cfg, in_region),
        cmt: report.cmt_solution(),
    }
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

    /// A Wood-Anderson-sized S burst on both horizontals of three stations
    /// 0.1–0.3° east of an event at `lat`, `lon0`.
    fn synthetic_records(lat: f64, lon0: f64) -> (Event, Vec<Station>, Vec<Trace>) {
        let t0 = 1_000_000.0;
        let mut e = ev(t0, lat);
        if let Some(o) = e.origin.as_mut() {
            o.hypo.lon = lon0;
        }
        let mut stations = Vec::new();
        let mut traces = Vec::new();
        for (k, dlon) in [0.1, 0.2, 0.3].iter().enumerate() {
            let lon = lon0 + dlon;
            let sta = format!("S{k}");
            let mut st = Station::new("TW", &sta, lat, lon, 0.0);
            for cha in ["HHZ", "HHN", "HHE"] {
                st.channels.push(ChannelInfo {
                    cha: cha.into(),
                    rate: 100.0,
                    sensitivity: Some(1e9),
                    units: ResponseUnits::Velocity,
                    ..Default::default()
                });
                let d = qn_core::geo::distance_km(lat, lon0, lat, lon);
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
        (e, stations, traces)
    }

    fn ml_only() -> MagnitudeConfig {
        MagnitudeConfig {
            mw: None,
            mpd: None,
            md: None,
            mj: None,
            ..MagnitudeConfig::default()
        }
    }

    /// A synthetic Wood-Anderson-sized S burst on both horizontals of three
    /// stations gives an ML; without an origin, nothing.
    #[test]
    fn ml_from_synthetic_records() {
        let (e, stations, traces) = synthetic_records(23.5, 121.0);
        let cfg = ml_only();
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

    /// The full outcome carries the same magnitudes as
    /// [`compute_magnitudes`], and flags ML and ML* out of region for an
    /// epicentre off Hokkaido (the 2026-12-18 M7.1); none in Taiwan.
    #[test]
    fn full_outcome_flags_taiwan_scales_outside_taiwan() {
        let cfg = ml_only();
        let (e, stations, traces) = synthetic_records(23.5, 121.0);
        let full = compute_magnitudes_full(&e, &stations, &traces, None, &[], &cfg, None);
        assert_eq!(
            full.magnitudes,
            compute_magnitudes(&e, &stations, &traces, None, &[], &cfg)
        );
        assert!(!full.magnitudes.is_empty());
        assert!(full.qualifiers.is_empty(), "{:?}", full.qualifiers);
        let (e, stations, traces) = synthetic_records(43.56, 146.49);
        let full = compute_magnitudes_full(&e, &stations, &traces, None, &[], &cfg, None);
        let types: Vec<&str> = full
            .qualifiers
            .iter()
            .map(|q| q.mag_type.as_str())
            .collect();
        assert_eq!(types, ["ML", "ML*"]);
        assert!(
            full.qualifiers
                .iter()
                .all(|q| q.out_of_region && !q.lower_bound)
        );
        // The same flags from the values alone.
        let hypo = e.origin.as_ref().map(|o| o.hypo);
        assert_eq!(
            value_qualifiers(&full.magnitudes, hypo.as_ref(), &cfg),
            full.qualifiers
        );
        assert!(value_qualifiers(&full.magnitudes, None, &cfg).is_empty());
    }

    /// With Mj on, the same records off Hokkaido give an Mj inside its
    /// region (no flag) while ML and ML* are out of theirs; in Taiwan the
    /// roles swap. The value rules agree with the measured flags.
    #[test]
    fn mj_flags_follow_its_own_region() {
        let cfg = MagnitudeConfig {
            mj: Some(qn_magnitude::MjConfig::default()),
            ..ml_only()
        };
        let types = |q: &[MagnitudeQualifier]| -> Vec<String> {
            q.iter().map(|q| q.mag_type.clone()).collect()
        };
        let (e, stations, traces) = synthetic_records(43.56, 146.49);
        let full = compute_magnitudes_full(&e, &stations, &traces, None, &[], &cfg, None);
        assert!(full.magnitudes.iter().any(|m| m.mag_type == MagType::Mj));
        assert_eq!(types(&full.qualifiers), ["ML", "ML*"]);
        let hypo = e.origin.as_ref().map(|o| o.hypo);
        assert_eq!(
            value_qualifiers(&full.magnitudes, hypo.as_ref(), &cfg),
            full.qualifiers
        );
        let (e, stations, traces) = synthetic_records(23.5, 121.0);
        let full = compute_magnitudes_full(&e, &stations, &traces, None, &[], &cfg, None);
        assert_eq!(types(&full.qualifiers), ["Mj"]);
        assert!(full.qualifiers[0].out_of_region && !full.qualifiers[0].deep_source);
        let hypo = e.origin.as_ref().map(|o| o.hypo);
        assert_eq!(
            value_qualifiers(&full.magnitudes, hypo.as_ref(), &cfg),
            full.qualifiers
        );
        let deep = Hypocenter {
            depth_km: 80.0,
            ..hypo.unwrap()
        };
        let q = value_qualifiers(&full.magnitudes, Some(&deep), &cfg);
        let mj = q.iter().find(|q| q.mag_type == "Mj").unwrap();
        assert!(mj.deep_source && mj.out_of_region);
        assert_eq!(source_place(None), SourcePlace::UNKNOWN);
        assert!(source_place(Some(&deep)).in_taiwan);
    }

    /// The Taiwan box of the association grid, edges included.
    #[test]
    fn calibration_region_is_the_taiwan_box() {
        assert!(in_calibration_region(23.5, 121.0));
        assert!(in_calibration_region(21.0, 118.5));
        assert!(in_calibration_region(26.5, 124.5));
        assert!(!in_calibration_region(43.56, 146.49));
        assert!(!in_calibration_region(22.0, 124.6));
        assert!(!in_calibration_region(20.9, 121.0));
        assert!(!in_calibration_region(f64::NAN, 121.0));
    }

    /// Value rules: Mpd 6.30 and Mw 6.58 are lower bounds, Md and Mw* carry
    /// none; nothing is flagged below the limits.
    #[test]
    fn value_qualifiers_flag_saturated_values() {
        let cfg = MagnitudeConfig::default();
        let mag = |t: MagType, v: f64| Magnitude {
            mag_type: t,
            value: v,
            uncertainty: f64::NAN,
            station_magnitudes: vec![],
        };
        let mags = [
            mag(MagType::Mw, 6.58),
            mag(MagType::Mpd, 6.30),
            mag(MagType::Md, 4.4),
            mag(MagType::MwStar, 7.0),
            mag(MagType::ML, 4.0),
        ];
        let taiwan = Hypocenter {
            time: 0.0,
            lat: 23.5,
            lon: 121.0,
            depth_km: 10.0,
        };
        let q = value_qualifiers(&mags, Some(&taiwan), &cfg);
        let got: Vec<(&str, Option<BoundReason>)> = q
            .iter()
            .map(|q| (q.mag_type.as_str(), q.bound_reason))
            .collect();
        assert_eq!(
            got,
            [
                ("Mw", Some(BoundReason::SpectralSaturation)),
                ("Mpd", Some(BoundReason::PdSaturation))
            ]
        );
        assert!(value_qualifiers(&mags[2..], Some(&taiwan), &cfg).is_empty());
    }
}
