//! Magnitudes of a located event: `qn_magnitude::compute_report` (gdms-eq's
//! `pipeline.measure`) fed from the pipeline's types.
//!
//! Responses: `qn_magnitude` reads each channel's overall sensitivity and
//! input units from the stations' [`ChannelInfo`](qn_core::ChannelInfo)s.
//! StationXML (qn-net) fills them; for SEED RESP files attach them with
//! [`crate::resp::attach_responses`].
//!
//! Travel times: [`MagnitudeTravelTimes`] puts the regional model and the
//! global table together, so the teleseismic scales' windows (mb, mB_BB,
//! Ms_20, Ms_BB, Mwp, Mwpd) come from the global table at teleseismic
//! distances.

use std::borrow::Cow;

use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{CmtSolution, Event, Hypocenter, Magnitude, Origin, Phase, Station, Trace, geo};
pub use qn_magnitude::{
    BoundReason, MagnitudeDiagnostic, MagnitudeQualifier, SourcePlace, WarningFacts, WarningReason,
};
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

/// Whether `mag` is a lower bound, out of its calibration region or deeper
/// than its formula: the flags `measured` with it (found by type), plus
/// those its value and `hypocentre` tell ([`qn_magnitude::qualify_value`]
/// on the default configuration the app measures with; [`source_place`]),
/// so magnitudes read from a file or the monitor are flagged too.
pub fn magnitude_flags(
    mag: &Magnitude,
    hypocentre: Option<&Hypocenter>,
    measured: &[MagnitudeQualifier],
) -> MagnitudeQualifier {
    let place = source_place(hypocentre);
    let by_value =
        qn_magnitude::qualify_value(mag.mag_type, mag.value, &MagnitudeConfig::default(), &place);
    let kind = mag.mag_type.to_string();
    match measured.iter().find(|q| q.mag_type == kind) {
        Some(measured) => {
            let mut flags = measured.clone();
            flags.merge(&by_value);
            flags
        }
        None => by_value,
    }
}

/// The headline (preferred) magnitude of `magnitudes` for an event at
/// `hypocentre`: [`qn_core::headline_magnitude`] with each one's
/// [`magnitude_flags`] (`measured`, plus what the value tells), so a lower
/// bound or a possibly inaccurate value gives way as the rule says. The one
/// rule every view and export headlines by.
pub fn headline_magnitude<'a>(
    magnitudes: &'a [Magnitude],
    hypocentre: Option<&Hypocenter>,
    measured: &[MagnitudeQualifier],
) -> Option<&'a Magnitude> {
    let depth = hypocentre.map_or(f64::NAN, |h| h.depth_km);
    qn_core::headline_magnitude(magnitudes, depth, |m| {
        let flags = magnitude_flags(m, hypocentre, measured);
        qn_core::HeadlineFlags {
            lower_bound: flags.lower_bound,
            out_of_region: flags.out_of_region,
            inaccurate: flags.is_inaccurate(),
        }
    })
}

/// Puts the possibly-inaccurate warnings of `magnitudes`
/// ([`qn_magnitude::magnitude_warnings`]) into `measured` (their
/// saturation and region flags, as [`MagnitudeReport::qualifiers`] gives
/// them), replacing any there and adding an entry for a magnitude that had
/// none. The rules read which magnitudes are lower bounds
/// ([`magnitude_flags`]), `facts` (the station windows and distances,
/// [`MagnitudeReport::warning_facts`]) and the event's reported magnitude:
/// its headline before the warnings ([`headline_magnitude`] at
/// `hypocentre`).
pub fn add_warnings(
    magnitudes: &[Magnitude],
    hypocentre: Option<&Hypocenter>,
    facts: &WarningFacts,
    measured: &mut Vec<MagnitudeQualifier>,
) {
    for q in measured.iter_mut() {
        q.warnings.clear();
    }
    measured.retain(MagnitudeQualifier::is_flagged);
    let reported = headline_magnitude(magnitudes, hypocentre, measured).map(|m| m.value);
    let warnings = qn_magnitude::magnitude_warnings(
        magnitudes,
        |m| magnitude_flags(m, hypocentre, measured).lower_bound,
        facts,
        reported,
    );
    for (mag_type, reasons) in warnings {
        let kind = mag_type.to_string();
        match measured.iter_mut().find(|q| q.mag_type == kind) {
            Some(q) => q.warnings = reasons,
            None => {
                let mut q = MagnitudeQualifier::new(mag_type, None, false);
                q.warnings = reasons;
                measured.push(q);
            }
        }
    }
}

/// [`headline_magnitude`] of `event` (its magnitudes and hypocentre).
pub fn event_headline<'a>(
    event: &'a Event,
    measured: &[MagnitudeQualifier],
) -> Option<&'a Magnitude> {
    headline_magnitude(
        &event.magnitudes,
        event.origin.as_ref().map(|o| &o.hypo),
        measured,
    )
}

/// What [`compute_magnitudes_full`] measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MagnitudeOutcome {
    /// The network magnitudes that could be determined.
    pub magnitudes: Vec<Magnitude>,
    /// Why each configured magnitude that is missing is missing.
    pub diagnostics: Vec<MagnitudeDiagnostic>,
    /// The saturation and region flags of `magnitudes`
    /// ([`MagnitudeReport::qualifiers`]) and their possibly-inaccurate
    /// warnings ([`add_warnings`]); flagged ones only.
    pub qualifiers: Vec<MagnitudeQualifier>,
    /// The CMT solution, when `Mw*` succeeded.
    pub cmt: Option<CmtSolution>,
    /// The W-phase moment tensor, when Mww succeeded
    /// ([`crate::wphase::WphaseRun::solution`]).
    pub wphase: Option<CmtSolution>,
    /// When records that would change Mww will exist
    /// ([`crate::wphase::WphaseRun::rerun_at`]): for the caller to measure
    /// again then. Not part of the measurement.
    pub wphase_rerun_at: Option<qn_core::Epoch>,
}

/// The farthest epicentral distance, km, at which the magnitude windows use
/// the regional model: a regional 1-D model is built for local and regional
/// distances (its first arrival far out is a head wave along the Moho, not
/// the P that dives through the mantle), so farther stations use the global
/// table.
pub const REGIONAL_TT_MAX_KM: f64 = 1000.0;

/// The travel times the magnitude windows use: the regional model out to
/// [`REGIONAL_TT_MAX_KM`] and the global table beyond, or the global table
/// for every station when the origin was located with it (`global_only`).
///
/// Within [`REGIONAL_TT_MAX_KM`] a station the regional model has no time
/// for (outside a 3-D grid) takes the global table's; beyond it the regional
/// model is never asked. Without a global table, stations beyond
/// [`REGIONAL_TT_MAX_KM`] have no time (the magnitudes skip them; the
/// teleseismic body waves still measure from a P pick).
pub struct MagnitudeTravelTimes<'a> {
    regional: Option<&'a dyn TravelTimeModel>,
    global: Option<&'a dyn TravelTimeModel>,
    global_only: bool,
    name: String,
}

impl<'a> MagnitudeTravelTimes<'a> {
    /// `regional` out to [`REGIONAL_TT_MAX_KM`] and `global` beyond, or
    /// `global` alone when `global_only` (and present).
    pub fn new(
        regional: Option<&'a dyn TravelTimeModel>,
        global: Option<&'a dyn TravelTimeModel>,
        global_only: bool,
    ) -> Self {
        let global_only = global_only && global.is_some();
        let name = match (regional, global) {
            (_, Some(g)) if global_only => g.name().to_string(),
            (Some(r), Some(g)) => format!("{} + {}", r.name(), g.name()),
            (Some(r), None) => r.name().to_string(),
            (None, Some(g)) => g.name().to_string(),
            (None, None) => String::new(),
        };
        Self {
            regional: if global_only { None } else { regional },
            global,
            global_only,
            name,
        }
    }

    /// Whether every station uses the global table.
    pub fn global_only(&self) -> bool {
        self.global_only
    }

    /// Whether there is any model at all (else pass `None` to the
    /// magnitudes, which then use the picks and a straight-ray model).
    pub fn is_empty(&self) -> bool {
        self.regional.is_none() && self.global.is_none()
    }
}

impl TravelTimeModel for MagnitudeTravelTimes<'_> {
    fn name(&self) -> &str {
        &self.name
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let global = || self.global.and_then(|g| g.travel_time(phase, src, rcv));
        if self.global_only {
            return global();
        }
        let km = geo::distance_km(src.lat, src.lon, rcv.lat, rcv.lon);
        // NaN coordinates: the regional model decides (it returns None).
        if km > REGIONAL_TT_MAX_KM {
            return global();
        }
        self.regional
            .and_then(|r| r.travel_time(phase, src, rcv))
            .or_else(global)
    }
}

/// Whether `origin` was located in a global table (its `velocity_model`
/// names a bundled model of [`qn_velocity::Scope::Global`], AK135 or
/// IASP91): its magnitudes then take every station's window from the global
/// table ([`MagnitudeTravelTimes`]'s `global_only`).
pub fn located_globally(origin: &Origin) -> bool {
    qn_velocity::BundledModel::from_name(&origin.velocity_model)
        .is_some_and(|m| m.scope() == qn_velocity::Scope::Global)
}

/// The bundled regional model `origin` was located in: the one its
/// `velocity_model` names, with or without station terms
/// ([`qn_velocity::terms::NAME_SUFFIX`]) — the chosen model, or another
/// region's the review desk kept in its place. Its magnitudes take the
/// windows within [`REGIONAL_TT_MAX_KM`] from that model's 1-D model
/// ([`crate::models::ModelRegistry::resolve_1d_of`]) instead of the default
/// 1-D. `None` for a global table, Swarm's default model, a custom model or
/// no name.
pub fn located_regionally(origin: &Origin) -> Option<qn_velocity::BundledModel> {
    let name = &origin.velocity_model;
    let name = name
        .strip_suffix(qn_velocity::terms::NAME_SUFFIX)
        .unwrap_or(name);
    qn_velocity::BundledModel::from_name(name).filter(|m| m.scope() == qn_velocity::Scope::Regional)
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

/// The network magnitudes that could be determined (ML, ML*, Mw, Mpd, Md,
/// Mj, mb, mB_BB, Ms_20, Ms_BB, Mwp, Mwpd, in that order), as
/// [`magnitude_report`] measures them.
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
/// from the event's epicentre, [`in_calibration_region`]) and warnings
/// ([`add_warnings`]), and optional CMT (`Mw*`), automatically excluding
/// stations that fail basic waveform QC.
pub fn compute_magnitudes_full(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
    gf_store: Option<&GfStore>,
) -> MagnitudeOutcome {
    compute_magnitudes_full_with(
        event,
        stations,
        traces,
        model,
        others,
        cfg,
        gf_store,
        |_| None,
    )
}

/// [`compute_magnitudes_full`] with the W-phase Mww: `wphase` is given the
/// magnitudes measured (its preliminary magnitude,
/// [`crate::wphase::preliminary_mw`]) and returns its run
/// ([`crate::wphase::measure_wphase`]), or `None` when it is not measured.
/// Its Mww joins the magnitudes (last) before their flags and warnings are
/// found, so it is compared with the other moment magnitudes; its
/// diagnostic joins the diagnostics.
#[allow(clippy::too_many_arguments)]
pub fn compute_magnitudes_full_with(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    model: Option<&dyn TravelTimeModel>,
    others: &[Hypocenter],
    cfg: &MagnitudeConfig,
    gf_store: Option<&GfStore>,
    wphase: impl FnOnce(&[Magnitude]) -> Option<crate::wphase::WphaseRun>,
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
    let mut diagnostics = report.diagnostics(cfg, gf_store.is_some(), !clean.is_empty());
    let in_region = event
        .origin
        .as_ref()
        .is_none_or(|o| in_calibration_region(o.hypo.lat, o.hypo.lon));
    let mut magnitudes = report.magnitudes();
    let run = wphase(&magnitudes).unwrap_or_default();
    magnitudes.extend(run.magnitude);
    diagnostics.extend(run.diagnostic);
    let mut qualifiers = report.qualifiers(cfg, in_region);
    add_warnings(
        &magnitudes,
        event.origin.as_ref().map(|o| &o.hypo),
        &report.warning_facts(),
        &mut qualifiers,
    );
    MagnitudeOutcome {
        magnitudes,
        diagnostics,
        qualifiers,
        cmt: report.cmt_solution(),
        wphase: run.solution,
        wphase_rerun_at: run.rerun_at,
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
    /// roles swap. The value rules agree with the measured flags. The Mj's
    /// three stations scatter by 0.42: a warning, which the values alone
    /// cannot tell.
    #[test]
    fn mj_flags_follow_its_own_region() {
        let cfg = MagnitudeConfig {
            mj: Some(qn_magnitude::MjConfig::default()),
            ..ml_only()
        };
        let types = |q: &[MagnitudeQualifier]| -> Vec<String> {
            q.iter().map(|q| q.mag_type.clone()).collect()
        };
        let unwarned = |q: &[MagnitudeQualifier]| -> Vec<MagnitudeQualifier> {
            q.iter()
                .map(|q| MagnitudeQualifier {
                    warnings: vec![],
                    ..q.clone()
                })
                .filter(MagnitudeQualifier::is_flagged)
                .collect()
        };
        let (e, stations, traces) = synthetic_records(43.56, 146.49);
        let full = compute_magnitudes_full(&e, &stations, &traces, None, &[], &cfg, None);
        assert!(full.magnitudes.iter().any(|m| m.mag_type == MagType::Mj));
        assert_eq!(types(&full.qualifiers), ["ML", "ML*", "Mj"]);
        assert_eq!(codes(&full.qualifiers, "Mj"), ["scatter"]);
        assert!(!full.qualifiers[2].lower_bound && !full.qualifiers[2].out_of_region);
        let hypo = e.origin.as_ref().map(|o| o.hypo);
        assert_eq!(
            value_qualifiers(&full.magnitudes, hypo.as_ref(), &cfg),
            unwarned(&full.qualifiers)
        );
        let (e, stations, traces) = synthetic_records(23.5, 121.0);
        let full = compute_magnitudes_full(&e, &stations, &traces, None, &[], &cfg, None);
        assert_eq!(types(&full.qualifiers), ["Mj"]);
        assert!(full.qualifiers[0].out_of_region && !full.qualifiers[0].deep_source);
        let hypo = e.origin.as_ref().map(|o| o.hypo);
        assert_eq!(
            value_qualifiers(&full.magnitudes, hypo.as_ref(), &cfg),
            unwarned(&full.qualifiers)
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

    /// A model with times only out to `max_km` (a 3-D grid's edge).
    struct Bounded(qn_core::traveltime::Homogeneous, f64, &'static str);

    impl TravelTimeModel for Bounded {
        fn name(&self) -> &str {
            self.2
        }
        fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
            (geo::distance_km(src.lat, src.lon, rcv.lat, rcv.lon) <= self.1)
                .then(|| self.0.travel_time(phase, src, rcv))
                .flatten()
        }
    }

    fn rcv_at_km(km: f64) -> Receiver {
        Receiver {
            id: "XX.STA".into(),
            lat: 0.0,
            lon: km / geo::KM_PER_DEG,
            elev_km: 0.0,
        }
    }

    /// Which model answered: the regional one (6 km/s), the global one
    /// (8 km/s), or none.
    fn source_of(m: &MagnitudeTravelTimes<'_>, km: f64) -> Option<&'static str> {
        let src = Source {
            lat: 0.0,
            lon: 0.0,
            depth_km: 0.0,
        };
        let t = m.travel_time(Phase::P, &src, &rcv_at_km(km))?.time;
        if (t - km / 6.0).abs() < 1e-6 {
            Some("regional")
        } else if (t - km / 8.0).abs() < 1e-6 {
            Some("global")
        } else {
            panic!("{t} s at {km} km")
        }
    }

    /// The regional model out to 1000 km (the global table where it has no
    /// time), the global table beyond; the global table everywhere for a
    /// globally located origin; nothing beyond 1000 km without one.
    #[test]
    fn magnitude_travel_times_switch_at_regional_distance() {
        let regional = Bounded(qn_core::traveltime::Homogeneous::new(6.0, 3.5), 600.0, "R");
        let global = Bounded(qn_core::traveltime::Homogeneous::new(8.0, 4.5), 1.0e5, "G");
        let both = MagnitudeTravelTimes::new(Some(&regional), Some(&global), false);
        assert_eq!(both.name(), "R + G");
        assert!(!both.global_only() && !both.is_empty());
        assert_eq!(source_of(&both, 100.0), Some("regional"));
        assert_eq!(source_of(&both, 600.0), Some("regional"));
        // Inside 1000 km but outside the regional model: the global table.
        assert_eq!(source_of(&both, 800.0), Some("global"));
        assert_eq!(source_of(&both, REGIONAL_TT_MAX_KM - 1.0), Some("global"));
        assert_eq!(source_of(&both, REGIONAL_TT_MAX_KM + 1.0), Some("global"));
        assert_eq!(source_of(&both, 3300.0), Some("global"));

        let wide = Bounded(qn_core::traveltime::Homogeneous::new(6.0, 3.5), 1.0e5, "R");
        let both = MagnitudeTravelTimes::new(Some(&wide), Some(&global), false);
        assert_eq!(source_of(&both, REGIONAL_TT_MAX_KM - 1.0), Some("regional"));
        // Beyond 1000 km the regional model is never asked.
        assert_eq!(source_of(&both, REGIONAL_TT_MAX_KM + 1.0), Some("global"));

        let only = MagnitudeTravelTimes::new(Some(&wide), Some(&global), true);
        assert!(only.global_only());
        assert_eq!(only.name(), "G");
        assert_eq!(source_of(&only, 50.0), Some("global"));

        let none = MagnitudeTravelTimes::new(Some(&wide), None, false);
        assert_eq!(none.name(), "R");
        assert_eq!(source_of(&none, 500.0), Some("regional"));
        assert_eq!(source_of(&none, REGIONAL_TT_MAX_KM + 1.0), None);
        // `global_only` without a global table: the regional model as usual.
        let none = MagnitudeTravelTimes::new(Some(&wide), None, true);
        assert!(!none.global_only());
        assert_eq!(source_of(&none, 500.0), Some("regional"));

        let empty = MagnitudeTravelTimes::new(None, None, false);
        assert!(empty.is_empty());
        assert_eq!(empty.name(), "");
        assert_eq!(source_of(&empty, 10.0), None);
        let global_alone = MagnitudeTravelTimes::new(None, Some(&global), false);
        assert_eq!(source_of(&global_alone, 10.0), Some("global"));
    }

    #[test]
    fn origins_located_in_a_global_table() {
        let located = |name: &str| {
            located_globally(&Origin {
                velocity_model: name.into(),
                ..Default::default()
            })
        };
        assert!(located("AK135"));
        assert!(located("IASP91"));
        assert!(located("ak135"));
        assert!(!located("Taiwan H14 1-D"));
        assert!(!located("TW-PS-H14 3-D"));
        assert!(!located("my custom model"));
        assert!(!located(""));
    }

    /// The regional model an origin names, station terms or not; none for
    /// a global table, Swarm's default, a custom model or no name.
    #[test]
    fn origins_located_in_a_regional_model() {
        let located = |name: &str| {
            located_regionally(&Origin {
                velocity_model: name.into(),
                ..Default::default()
            })
            .map(qn_velocity::BundledModel::id)
        };
        assert_eq!(located("JMA2001"), Some("jma2001"));
        assert_eq!(located("JMA2020A"), Some("jma2020a"));
        assert_eq!(located("Taiwan 1-D + station terms"), Some("taiwan_1d"));
        assert_eq!(located("Taiwan H14 1-D"), Some("taiwan_h14_1d"));
        assert_eq!(located("TW-PS-H14 3-D + station terms"), Some("tw_ps_h14"));
        assert_eq!(located("NEIC WUS"), Some("neic_wus"));
        assert_eq!(located("AK135"), None);
        assert_eq!(located("IASP91"), None);
        assert_eq!(located("Swarm default"), None);
        assert_eq!(located("my custom model"), None);
        assert_eq!(located(""), None);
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

    /// A magnitude from `n` used stations.
    fn counted(t: MagType, v: f64, n: usize) -> Magnitude {
        let sm = |i: usize| qn_core::StationMagnitude {
            station: qn_core::StationId::new("IU", &format!("S{i}")),
            channel: "BHZ".into(),
            mag_type: t,
            value: v,
            amplitude: f64::NAN,
            period: None,
            distance_km: 5_000.0,
            used: true,
        };
        Magnitude {
            mag_type: t,
            value: v,
            uncertainty: f64::NAN,
            station_magnitudes: (0..n).map(sm).collect(),
        }
    }

    /// The flags measured with a magnitude add to those its value tells;
    /// a magnitude measured without flags gets the value's.
    #[test]
    fn magnitude_flags_merge_measured_and_value() {
        let taiwan = Hypocenter {
            time: 0.0,
            lat: 23.5,
            lon: 121.0,
            depth_km: 10.0,
        };
        let mw = counted(MagType::Mw, 5.9, 6);
        assert!(!magnitude_flags(&mw, Some(&taiwan), &[]).is_flagged());
        let corner =
            MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::CornerBelowBand), false);
        let flags = magnitude_flags(&mw, Some(&taiwan), std::slice::from_ref(&corner));
        assert_eq!(flags.bound_reason, Some(BoundReason::CornerBelowBand));
        let mwp = counted(MagType::Mwp, 7.6, 12);
        let flags = magnitude_flags(&mwp, None, std::slice::from_ref(&corner));
        assert_eq!(flags.bound_reason, Some(BoundReason::MwpSaturation));
    }

    /// The headline with the flags the app knows: a saturated Mw (6.58 is
    /// a lower bound by value) gives way to the Mwp; a saturated Mwp stays;
    /// a measured lower bound counts as one; the event form reads the
    /// event's hypocentre.
    #[test]
    fn headline_magnitude_applies_the_flags() {
        let hokkaido = Hypocenter {
            time: 0.0,
            lat: 44.03,
            lon: 147.61,
            depth_km: 40.0,
        };
        let mags = [
            counted(MagType::Mw, 6.58, 5),
            counted(MagType::Mj, 7.51, 20),
            counted(MagType::Mwp, 7.15, 30),
            counted(MagType::Mwpd, 7.11, 30),
        ];
        let head = |mags: &[Magnitude], measured: &[MagnitudeQualifier]| {
            headline_magnitude(mags, Some(&hokkaido), measured).map(|m| (m.mag_type, m.value))
        };
        assert_eq!(head(&mags, &[]), Some((MagType::Mwp, 7.15)));
        assert_eq!(head(&mags[1..], &[]), Some((MagType::Mwp, 7.15)));
        let saturated = [
            counted(MagType::Mwp, 7.6, 30),
            counted(MagType::Mj, 7.9, 20),
        ];
        assert_eq!(head(&saturated, &[]), Some((MagType::Mwp, 7.6)));
        assert!(magnitude_flags(&saturated[0], Some(&hokkaido), &[]).lower_bound);
        // A Mw 5.9 bounded only by its measurement gives way to the Mj.
        let mags = [counted(MagType::Mw, 5.9, 5), counted(MagType::Mj, 6.1, 20)];
        let corner =
            MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::CornerBelowBand), false);
        assert_eq!(head(&mags, &[]), Some((MagType::Mw, 5.9)));
        assert_eq!(head(&mags, &[corner]), Some((MagType::Mj, 6.1)));
        let mut e = ev(0.0, 44.03);
        e.origin.as_mut().unwrap().hypo = hokkaido;
        e.magnitudes = vec![
            counted(MagType::Mw, 6.58, 5),
            counted(MagType::Mj, 7.51, 20),
        ];
        assert_eq!(
            event_headline(&e, &[]).map(|m| m.mag_type),
            Some(MagType::Mj)
        );
        assert_eq!(
            e.preferred_magnitude().map(|m| m.mag_type),
            Some(MagType::Mw)
        );
    }
    /// The 2026-07-28 Kumamoto Mww 6.8 as the desk measured it (Mw ≥6.30
    /// from a 160 MPa corner, Mpd 6.55 and mb 6.27 saturated), with the
    /// teleseismic scales the global stations gave.
    fn kumamoto() -> (Hypocenter, Vec<Magnitude>, Vec<MagnitudeQualifier>) {
        let hypo = Hypocenter {
            time: 0.0,
            lat: 32.639,
            lon: 130.665,
            depth_km: 11.0,
        };
        let sd = |t: MagType, v: f64, sd: f64, n: usize| Magnitude {
            uncertainty: sd,
            ..counted(t, v, n)
        };
        let mags = vec![
            sd(MagType::Mw, 6.30, 0.20, 37),
            sd(MagType::Mpd, 6.55, 0.25, 28),
            sd(MagType::Mj, 6.82, 0.40, 40),
            sd(MagType::Mb, 6.27, 0.25, 20),
            sd(MagType::MbBb, 6.70, 0.20, 22),
            sd(MagType::Mwp, 6.65, 0.20, 16),
            sd(MagType::Mwpd, 6.71, 0.20, 10),
        ];
        let measured = vec![MagnitudeQualifier::new(
            MagType::Mw,
            Some(BoundReason::StressDropImplausible),
            false,
        )];
        (hypo, mags, measured)
    }

    fn codes(q: &[MagnitudeQualifier], t: &str) -> Vec<&'static str> {
        q.iter()
            .find(|q| q.mag_type == t)
            .map_or_else(Vec::new, |q| q.warnings.iter().map(|w| w.code()).collect())
    }

    /// The warnings go into the flags: Mw (short windows for the reported
    /// Mwp 6.65, 0.38 from the median of Mwp and Mwpd, 0.25 below the Mpd
    /// lower bound) and Mj (stations within the rupture length, scatter);
    /// Mwp, Mwpd and mB_BB clean. The headline stays Mwp 6.65. Adding them
    /// again changes nothing.
    #[test]
    fn add_warnings_flags_kumamoto() {
        let (hypo, mags, mut q) = kumamoto();
        let windows = |short: usize| WarningFacts {
            mw_windows_s: (0..37)
                .map(|i| if i < short { 5.0 } else { 20.0 })
                .collect(),
            epicentral_km: vec![(
                MagType::Mj,
                (0..40).map(|i| if i < 5 { 20.0 } else { 80.0 }).collect(),
            )],
        };
        add_warnings(&mags, Some(&hypo), &windows(12), &mut q);
        assert_eq!(
            codes(&q, "Mw"),
            ["short_window", "moment_mismatch", "below_lower_bound"]
        );
        let mw = q.iter().find(|q| q.mag_type == "Mw").unwrap();
        assert!(mw.lower_bound && mw.is_inaccurate());
        assert_eq!(codes(&q, "Mj"), ["near_rupture", "scatter"]);
        for t in ["Mwp", "Mwpd", "mB_BB", "mb", "Mpd"] {
            assert!(codes(&q, t).is_empty(), "{t}: {:?}", codes(&q, t));
        }
        assert_eq!(
            headline_magnitude(&mags, Some(&hypo), &q).map(|m| (m.mag_type, m.value)),
            Some((MagType::Mwp, 6.65))
        );
        let again = {
            let mut a = q.clone();
            add_warnings(&mags, Some(&hypo), &windows(12), &mut a);
            a
        };
        assert_eq!(again, q);
        // 9 short windows of 37 is under a quarter.
        let (_, _, mut q) = kumamoto();
        add_warnings(&mags, Some(&hypo), &windows(9), &mut q);
        assert_eq!(codes(&q, "Mw"), ["moment_mismatch", "below_lower_bound"]);
        // An entry that held only warnings goes when they do.
        let mut q = vec![MagnitudeQualifier::new(MagType::Mwp, None, false)];
        q[0].warnings = vec![WarningReason::FewStations { n: 1 }];
        let mwp = [counted(MagType::Mwp, 6.65, 16)];
        add_warnings(&mwp, Some(&hypo), &WarningFacts::default(), &mut q);
        assert!(q.is_empty(), "{q:?}");
    }

    /// A flagged value gives way like a lower bound when a sound one follows
    /// in the chain; offline (no teleseismic scales) the Mj, flagged as
    /// well, still takes over from the lower-bound Mw, and an Mw that is
    /// only flagged stays.
    #[test]
    fn headline_yields_a_flagged_value() {
        let (hypo, mags, mut q) = kumamoto();
        let facts = WarningFacts {
            mw_windows_s: vec![5.0; 37],
            epicentral_km: vec![(MagType::Mj, vec![10.0; 40])],
        };
        add_warnings(&mags, Some(&hypo), &facts, &mut q);
        let head = |mags: &[Magnitude], q: &[MagnitudeQualifier]| {
            headline_magnitude(mags, Some(&hypo), q).map(|m| (m.mag_type, m.value))
        };
        assert_eq!(head(&mags, &q), Some((MagType::Mwp, 6.65)));
        let offline: Vec<Magnitude> = mags
            .iter()
            .filter(|m| matches!(m.mag_type, MagType::Mw | MagType::Mj | MagType::Mpd))
            .cloned()
            .collect();
        let (_, _, mut q) = kumamoto();
        add_warnings(&offline, Some(&hypo), &facts, &mut q);
        assert!(!codes(&q, "Mj").is_empty());
        assert_eq!(head(&offline, &q), Some((MagType::Mj, 6.82)));
        // Mw only flagged (not a lower bound), Mj flagged too: Mw stays.
        let mut q = vec![MagnitudeQualifier::new(MagType::Mw, None, false)];
        q[0].warnings = vec![WarningReason::FewStations { n: 2 }];
        let mut mj = MagnitudeQualifier::new(MagType::Mj, None, false);
        mj.warnings = vec![WarningReason::Scatter { sigma: 0.4, n: 40 }];
        q.push(mj);
        let two = [counted(MagType::Mw, 5.2, 2), counted(MagType::Mj, 5.6, 40)];
        assert_eq!(head(&two, &q), Some((MagType::Mw, 5.2)));
        // With a sound Mj, the flagged Mw gives way.
        q.pop();
        assert_eq!(head(&two, &q), Some((MagType::Mj, 5.6)));
    }
}
