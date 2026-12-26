//! All magnitudes of a located event in one call — gdms-eq's
//! `pipeline.measure`: at the stations whose picks located the event, ML and
//! Mw from predicted P/S windows, Mpd from the P picks, each window ending
//! where the next located event arrives; plus Md and Mj when configured,
//! and the IASPEI teleseismic scales (mb, mB_BB, Ms_20, Ms_BB) at every
//! station with vertical records ([`crate::teleseismic`]).

use crate::cmt::{CmtFailure, CmtResult, GfStore, measure_cmt_diagnosed};
use crate::config::MagnitudeConfig;
use crate::input::{Instrument3C, group_instruments};
use crate::md::{MdResult, MdSite, measure_md};
use crate::mj::{MjResult, MjSite, measure_mj};
use crate::ml::{ML_PRE_P_S, MlResult, MlSite, measure_ml, rescale};
use crate::mw::{MwResult, MwSite, measure_mw};
use crate::pd::{PD_MIN_LEAD_S, PdResult, PdSite, measure_pd};
use crate::qualifier::MagnitudeQualifier;
use crate::teleseismic::{TeleResult, TeleScale, measure_all, receiver};
use qn_core::traveltime::{Homogeneous, Receiver, Source, TravelTimeModel};
use qn_core::{
    CmtSolution, Epoch, Event, Hypocenter, MagType, Magnitude, Phase, Station, StationId, Trace,
    geo,
};
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Machine-readable explanation for why a configured magnitude was not produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagnitudeDiagnostic {
    /// Magnitude type (`"ML"`, `"ML*"`, `"Mw"`, `"Mw*"`, `"Mpd"`, `"Md"`,
    /// `"Mj"`, `"mb"`, `"mB_BB"`, `"Ms_20"`, `"Ms_BB"`).
    pub mag_type: String,
    /// Structured reason key for UI localization: `no_waveforms`,
    /// `no_response`, `missing_horizontal`, `clipped`,
    /// `insufficient_waveform`, `record_starts_late` (triggered records
    /// starting too close to P or after it; detail: the lead before P the
    /// magnitude needs, `22 s`), `record_ends_early` (records ending before
    /// the signal does; detail `coda` for Md, `peak` for Mj), `no_broadband`
    /// (only short-period sensors), `low_snr`, `out_of_range` (every station
    /// beyond the formula's distance; detail `≤150 km`), `too_few_stations`,
    /// `no_p_picks`, `saturated` (Md withheld; detail `above_limit` or
    /// `record_limited`), and `Mw*`'s own. The teleseismic scales add
    /// `too_deep` (Ms; detail `≤60 km`), `wrong_band`,
    /// `period_out_of_range` (detail: the range, `18–22 s`) and
    /// `no_data_in_window` (detail: how many seconds after the origin the
    /// records would have to reach); their `out_of_range` detail is in
    /// degrees (`20°–100°`) ([`TeleResult::diagnostic`]).
    pub reason: String,
    /// Optional extra detail (e.g. frequency band, distance range, or `Mw*` discrepancy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Qualifying station count before the minimum-station gate.
    pub n_valid: usize,
    /// Minimum stations required for this magnitude.
    pub min_stations: usize,
}

/// Mw's noise window must hold 2 s ending 0.5 s before P
/// ([`crate::mw::station_spectrum`]): the record must start 2.5 s before P.
const MW_MIN_LEAD_S: f64 = 2.5;

/// What a magnitude needs of its records, for the details of
/// [`MagnitudeDiagnostic`]: its distance limit (km), how long before P a
/// record must start (s; `None`: no pre-P window), and what a record ending
/// early cuts off (`coda`, `peak`).
struct Needs {
    limit_km: f64,
    lead_s: Option<f64>,
    cut: Option<&'static str>,
}

/// A diagnostic's detail: the distance limit of `out_of_range` (`≤150 km`),
/// the lead before P of `record_starts_late` (`22 s`), what
/// `record_ends_early` cut off; `None` for other reasons.
fn reason_detail(reason: &str, needs: &Needs) -> Option<String> {
    match reason {
        "out_of_range" => Some(format!("≤{:.0} km", needs.limit_km)),
        "record_starts_late" => needs.lead_s.map(|s| format!("{s} s")),
        "record_ends_early" => needs.cut.map(str::to_string),
        _ => None,
    }
}

/// The diagnostic code of the commonest kind among `skipped` (each
/// `"ID: reason"`; only the reason is read): `no_response`,
/// `missing_horizontal`, `clipped`, `insufficient_waveform` (gaps, a next
/// event, a short P window, horizontals of different sampling rates),
/// `record_starts_late` (`record starts …`, `no noise window before P`),
/// `record_ends_early` (`record ends …`, `coda not ended`), `no_broadband`
/// (`short-period sensor`), `low_snr`; or `out_of_range` when every skip is a
/// site `beyond N km` — the stations in range say why the magnitude failed,
/// however many lie beyond.
/// `no_waveforms` without traces, else `too_few_stations`.
fn classify_skip_reason(skipped: &[String], has_traces: bool) -> &'static str {
    if !has_traces {
        return "no_waveforms";
    }
    let codes: Vec<&str> = skipped
        .iter()
        // Station and instrument codes could read as a reason ("…GAPS…").
        .map(|s| skip_code(s.split_once(": ").map_or(s, |(_, reason)| reason)))
        .collect();
    let count = |code: &str| codes.iter().filter(|c| **c == code).count();
    // The later of two as common wins.
    let commonest = [
        "no_response",
        "missing_horizontal",
        "clipped",
        "insufficient_waveform",
        "record_starts_late",
        "record_ends_early",
        "no_broadband",
        "low_snr",
    ]
    .into_iter()
    .max_by_key(|code| count(code))
    .filter(|code| count(code) > 0);
    match commonest {
        Some(code) => code,
        None if !codes.is_empty() && count("out_of_range") == codes.len() => "out_of_range",
        None => "too_few_stations",
    }
}

/// One skip's kind ([`classify_skip_reason`]); empty for a reason of none.
fn skip_code(reason: &str) -> &'static str {
    let reason = reason.to_ascii_lowercase();
    let starts = |s: &str| reason.starts_with(s);
    let says = |any: &[&str]| any.iter().any(|s| reason.contains(s));
    if starts("beyond ") {
        "out_of_range"
    } else if says(&["no resp", "resp input unit"]) {
        "no_response"
    } else if says(&["missing"]) && says(&["n ", "e ", "wave:"]) {
        "missing_horizontal"
    } else if says(&["clipped"]) {
        "clipped"
    } else if starts("record starts") || says(&["no noise window"]) {
        "record_starts_late"
    } else if starts("record ends") || says(&["coda not ended"]) {
        "record_ends_early"
    } else if says(&["short-period"]) {
        "no_broadband"
    } else if says(&[
        "gaps",
        "does not cover",
        "short record",
        "next event",
        "p window",
        "coda longer",
        "rates differ",
    ]) {
        "insufficient_waveform"
    } else if says(&["snr", "band above noise", "no signal"]) {
        "low_snr"
    } else {
        ""
    }
}

/// The diagnostic of a magnitude that could not be determined, from how many
/// stations it measured and what it skipped (`None`: not computed).
fn undetermined(
    mag_type: MagType,
    measured: Option<(usize, &[String])>,
    min_stations: usize,
    has_traces: bool,
    needs: &Needs,
) -> MagnitudeDiagnostic {
    let (n_valid, skipped) = measured.unwrap_or_default();
    let reason = classify_skip_reason(skipped, has_traces);
    MagnitudeDiagnostic {
        mag_type: mag_type.to_string(),
        reason: reason.into(),
        detail: reason_detail(reason, needs),
        n_valid,
        min_stations: min_stations.max(1),
    }
}

/// What [`compute_report`] reads.
#[derive(Clone, Copy)]
pub struct MagnitudeInput<'a> {
    /// The event: its origin (required) and picks.
    pub event: &'a Event,
    /// Station metadata (coordinates, responses).
    pub stations: &'a [Station],
    /// Raw waveforms in counts, any number of segments per channel.
    pub traces: &'a [Trace],
    /// Predicts P and S at each station (gdms-eq uses its model's times, not
    /// the picks, for the ML and Mw windows). Without one, P comes from the
    /// pick (or `R / 6 km/s`) and S from P by `vp_vs`.
    pub travel_times: Option<&'a dyn TravelTimeModel>,
    /// Other located events: a measurement window ends 1 s before the first
    /// one that follows within two minutes reaches the station.
    pub later_events: &'a [Hypocenter],
}

/// Every magnitude's detailed result (`None`: not configured, or no origin).
#[derive(Clone, Debug, Default)]
pub struct MagnitudeReport {
    /// ML on the configured scale (default Shin 1993).
    pub ml: Option<MlResult>,
    /// ML* on `star_scale` (default Guan 2020), from the same readings.
    pub ml_star: Option<MlResult>,
    /// Mpd (P-wave initial peak displacement).
    pub mpd: Option<PdResult>,
    /// Mw (S-wave Brune spectral fit).
    pub mw: Option<MwResult>,
    /// Mw* (CMT centroid moment tensor inversion).
    pub cmt: Option<CmtResult>,
    /// Exact diagnostic when CMT (`Mw*` / focal mechanism / waveform fit) did not succeed.
    pub cmt_failure: Option<CmtFailure>,
    /// Md (coda duration magnitude).
    pub md: Option<MdResult>,
    /// Mj (JMA displacement magnitude).
    pub mj: Option<MjResult>,
    /// mb (IASPEI short-period body-wave magnitude).
    pub mb: Option<TeleResult>,
    /// mB_BB (IASPEI broadband body-wave magnitude).
    pub mb_bb: Option<TeleResult>,
    /// Ms_20 (IASPEI 20 s surface-wave magnitude).
    pub ms_20: Option<TeleResult>,
    /// Ms_BB (IASPEI broadband surface-wave magnitude).
    pub ms_bb: Option<TeleResult>,
    /// Mwp (P-wave moment magnitude, Tsuboi et al. 1995; [`crate::mwp`]).
    pub mwp: Option<TeleResult>,
    /// Mwpd (duration–amplitude moment magnitude, Lomax & Michelini 2009;
    /// [`crate::mwpd`]).
    pub mwpd: Option<TeleResult>,
}

impl MagnitudeReport {
    /// The teleseismic results that were computed, in report order (mb,
    /// mB_BB, Ms_20, Ms_BB, Mwp, Mwpd).
    pub fn teleseismic(&self) -> impl Iterator<Item = &TeleResult> {
        [
            &self.mb,
            &self.mb_bb,
            &self.ms_20,
            &self.ms_bb,
            &self.mwp,
            &self.mwpd,
        ]
        .into_iter()
        .flatten()
    }

    /// The network magnitudes that could be determined, in gdms-eq's order
    /// (`ML`, `ML*`, `Mw`, `Mw*`, `Mpd`, `Md`), then `Mj`, `mb`, `mB_BB`,
    /// `Ms_20`, `Ms_BB`, `Mwp`, `Mwpd`.
    pub fn magnitudes(&self) -> Vec<Magnitude> {
        [
            self.ml
                .as_ref()
                .and_then(|r| r.to_magnitude_as(MagType::ML)),
            self.ml_star
                .as_ref()
                .and_then(|r| r.to_magnitude_as(MagType::MlStar)),
            self.mw.as_ref().and_then(MwResult::to_magnitude),
            self.cmt.as_ref().and_then(CmtResult::to_magnitude),
            self.mpd.as_ref().and_then(PdResult::to_magnitude),
            self.md.as_ref().and_then(MdResult::to_magnitude),
            self.mj.as_ref().and_then(MjResult::to_magnitude),
        ]
        .into_iter()
        .flatten()
        .chain(self.teleseismic().filter_map(TeleResult::to_magnitude))
        .collect()
    }

    /// The saturation and region flags of the magnitudes
    /// [`Self::magnitudes`] reports, those with any flag only:
    /// [`MlResult::bound_reason`] for ML and ML* (each on its own value) and
    /// `out_of_region` on a Taiwan scale ([`crate::MlScale::is_taiwan`]) when
    /// `in_region` is false; [`MwResult::bound_reason`]; Mw* `out_of_region`
    /// too, its Green's functions being those of a Taiwan crust;
    /// [`PdResult::bound_reason`]; [`MjResult::qualifier`] (its own region,
    /// Japan, and depth); [`TeleResult::qualifier`]. `in_region`: whether
    /// the epicentre lies in the region the Taiwan scales were calibrated
    /// and the Green's functions computed for.
    pub fn qualifiers(&self, cfg: &MagnitudeConfig, in_region: bool) -> Vec<MagnitudeQualifier> {
        let taiwan = |scale: Option<crate::MlScale>| scale.is_some_and(|s| s.is_taiwan());
        let ml_cfg = cfg.ml.as_ref();
        let ml = |r: &Option<MlResult>, t: MagType, scale: Option<crate::MlScale>| {
            r.as_ref()
                .filter(|r| r.ml.is_finite())
                .map(|r| MagnitudeQualifier::new(t, r.bound_reason(), !in_region && taiwan(scale)))
        };
        [
            ml(&self.ml, MagType::ML, ml_cfg.map(|c| c.scale)),
            ml(
                &self.ml_star,
                MagType::MlStar,
                ml_cfg.and_then(|c| c.star_scale),
            ),
            self.mw
                .as_ref()
                .filter(|r| r.mw.is_finite())
                .map(|r| MagnitudeQualifier::new(MagType::Mw, r.bound_reason(), false)),
            self.cmt
                .as_ref()
                .and_then(CmtResult::to_magnitude)
                .map(|m| MagnitudeQualifier::new(m.mag_type, None, !in_region)),
            self.mpd
                .as_ref()
                .filter(|r| r.m.is_finite())
                .map(|r| MagnitudeQualifier::new(MagType::Mpd, r.bound_reason(), false)),
            self.mj.as_ref().and_then(MjResult::qualifier),
        ]
        .into_iter()
        .flatten()
        .chain(self.teleseismic().filter_map(TeleResult::qualifier))
        .filter(MagnitudeQualifier::is_flagged)
        .collect()
    }

    /// The CMT focal mechanism / centroid solution, when `Mw*` succeeded.
    pub fn cmt_solution(&self) -> Option<CmtSolution> {
        self.cmt.as_ref().map(CmtResult::to_solution)
    }

    /// Diagnostics for every configured magnitude (`ML`, `ML*`, `Mw`, `Mw*`,
    /// `Mpd`, `Md`, `Mj`, then the teleseismic scales) that could not be
    /// determined, explaining why.
    pub fn diagnostics(
        &self,
        cfg: &MagnitudeConfig,
        has_gf: bool,
        has_traces: bool,
    ) -> Vec<MagnitudeDiagnostic> {
        let mut out = Vec::new();
        let ml_measured = |r: &Option<MlResult>, mag_type| {
            r.as_ref()
                .is_some_and(|r| r.to_magnitude_as(mag_type).is_some())
        };
        let ml = cfg.ml.as_ref().and_then(|c| {
            let of = |mag_type, r: &Option<MlResult>| {
                undetermined(
                    mag_type,
                    r.as_ref().map(|r| (r.n, r.skipped.as_slice())),
                    c.min_stations,
                    has_traces,
                    &Needs {
                        limit_km: c.with_defaults().max_dist_km,
                        lead_s: Some(ML_PRE_P_S),
                        cut: None,
                    },
                )
            };
            let ml = (!ml_measured(&self.ml, MagType::ML)).then(|| of(MagType::ML, &self.ml));
            out.extend(ml.clone());
            if c.star_scale.is_some() && !ml_measured(&self.ml_star, MagType::MlStar) {
                // ML* reads ML's stations: what stopped ML stopped it.
                let star = if ml.is_some() {
                    &self.ml
                } else {
                    &self.ml_star
                };
                out.push(of(MagType::MlStar, star));
            }
            ml
        });

        let mw_measured = self.mw.as_ref().and_then(MwResult::to_magnitude).is_some();
        let mw = cfg.mw.as_ref().filter(|_| !mw_measured).map(|c| {
            undetermined(
                MagType::Mw,
                self.mw.as_ref().map(|r| (r.n, r.skipped.as_slice())),
                c.min_stations,
                has_traces,
                &Needs {
                    limit_km: c.with_defaults().max_r,
                    lead_s: Some(MW_MIN_LEAD_S),
                    cut: None,
                },
            )
        });
        out.extend(mw.clone());

        if self
            .cmt
            .as_ref()
            .and_then(CmtResult::to_magnitude)
            .is_none()
        {
            let (reason, detail, n_valid, min_stations) = if let Some(f) = &self.cmt_failure {
                (
                    f.reason.as_str(),
                    f.detail.clone(),
                    f.n_valid,
                    f.min_stations,
                )
            } else {
                let stopped = |reason: &str| {
                    [&ml, &mw]
                        .iter()
                        .any(|d| d.as_ref().is_some_and(|d| d.reason == reason))
                };
                let reason = if !has_gf {
                    "no_gf"
                } else if !has_traces {
                    "no_waveforms"
                } else if stopped("no_response") {
                    "no_response"
                } else if stopped("missing_horizontal") {
                    "missing_broadband_3c"
                } else {
                    "inversion_failed"
                };
                (reason, None, 0, 3)
            };
            out.push(MagnitudeDiagnostic {
                mag_type: "Mw*".into(),
                reason: reason.into(),
                detail,
                n_valid,
                min_stations,
            });
        }

        let mpd_measured = self.mpd.as_ref().and_then(PdResult::to_magnitude).is_some();
        if let Some(c) = cfg.mpd.as_ref().filter(|_| !mpd_measured) {
            let mut d = undetermined(
                MagType::Mpd,
                self.mpd.as_ref().map(|r| (r.n, r.skipped.as_slice())),
                c.min_stations,
                has_traces,
                &Needs {
                    limit_km: c.with_defaults().max_r,
                    lead_s: Some(PD_MIN_LEAD_S),
                    cut: None,
                },
            );
            let no_sites = self
                .mpd
                .as_ref()
                .is_none_or(|r| r.stations.is_empty() && r.skipped.is_empty());
            if has_traces && no_sites {
                d.reason = "no_p_picks".into();
            }
            out.push(d);
        }

        if let Some(c) = &cfg.md {
            let withheld = self.md.as_ref().and_then(|r| r.withheld.map(|w| (r.n, w)));
            if let Some((n_valid, w)) = withheld {
                // Measured, but saturated or cut short by the records.
                out.push(MagnitudeDiagnostic {
                    mag_type: "Md".into(),
                    reason: "saturated".into(),
                    detail: Some(w.code().into()),
                    n_valid,
                    min_stations: c.min_stations.max(1),
                });
            } else if self.md.as_ref().and_then(MdResult::to_magnitude).is_none() {
                out.push(undetermined(
                    MagType::Md,
                    self.md.as_ref().map(|r| (r.n, r.skipped.as_slice())),
                    c.min_stations,
                    has_traces,
                    &Needs {
                        limit_km: c.max_dist_km,
                        // The noise window ends 1 s before P.
                        lead_s: Some(c.noise_window_s + 1.0),
                        cut: Some("coda"),
                    },
                ));
            }
        }

        let mj_measured = self.mj.as_ref().and_then(MjResult::to_magnitude).is_some();
        if let Some(c) = cfg.mj.as_ref().filter(|_| !mj_measured) {
            out.push(undetermined(
                MagType::Mj,
                self.mj.as_ref().map(|r| (r.n, r.skipped.as_slice())),
                c.min_stations,
                has_traces,
                &Needs {
                    limit_km: c.with_defaults().max_dist_km,
                    lead_s: None,
                    cut: Some("peak"),
                },
            ));
        }

        for scale in TeleScale::ALL {
            let Some(c) = cfg.tele(scale) else {
                continue;
            };
            let result = match scale {
                TeleScale::Mb => &self.mb,
                TeleScale::MbBb => &self.mb_bb,
                TeleScale::Ms20 => &self.ms_20,
                TeleScale::MsBb => &self.ms_bb,
                TeleScale::Mwp => &self.mwp,
                TeleScale::Mwpd => &self.mwpd,
            };
            match result {
                Some(r) => out.extend(r.diagnostic(has_traces)),
                None => out.push(MagnitudeDiagnostic {
                    mag_type: scale.mag_type().to_string(),
                    reason: classify_skip_reason(&[], has_traces).into(),
                    detail: None,
                    n_valid: 0,
                    min_stations: c.min_stations.max(1),
                }),
            }
        }
        out
    }
}

/// Default P velocity of the fallback straight-ray model, km/s.
const FALLBACK_VP: f64 = 6.0;

struct Sta<'a> {
    station: &'a Station,
    delta: f64,
    r: f64,
    tp: Epoch,
    ts: Epoch,
    pick_p: Option<Epoch>,
    until: Option<Epoch>,
    instruments: Vec<Instrument3C>,
}

/// gdms-eq `nextArrival`: when the first event after `origin` (within two
/// minutes) reaches the station, less 1 s.
fn next_arrival(
    origin: &Hypocenter,
    later: &[Hypocenter],
    rcv: &Receiver,
    tt: &dyn TravelTimeModel,
) -> Option<Epoch> {
    later
        .iter()
        .filter(|h| h.time > origin.time && h.time - origin.time <= 120.0)
        .filter_map(|h| {
            let src = Source {
                lat: h.lat,
                lon: h.lon,
                depth_km: h.depth_km,
            };
            tt.travel_time(Phase::P, &src, rcv)
                .map(|t| h.time + t.time - 1.0)
        })
        .min_by(f64::total_cmp)
}

/// S velocity at the source from the model: the vertical slowness of S
/// straight up (gdms-eq `Travel('S', 0, depth, 0).DtDz`).
fn beta_from_model(tt: &dyn TravelTimeModel, h: &Hypocenter) -> Option<f64> {
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let rcv = Receiver {
        id: String::new(),
        lat: h.lat,
        lon: h.lon,
        elev_km: 0.0,
    };
    let d = tt.travel_time(Phase::S, &src, &rcv)?.dtdz;
    (d > 0.0 && d.is_finite()).then(|| 1.0 / d)
}

/// The detailed results of every configured magnitude.
pub fn compute_report(input: &MagnitudeInput, cfg: &MagnitudeConfig) -> MagnitudeReport {
    let Some(origin) = input.event.origin.as_ref() else {
        return MagnitudeReport::default();
    };
    let h = origin.hypo;
    let ev = input.event;
    // Detecting stations: those with a used arrival (or any pick when the
    // origin lists no arrivals), and their P picks.
    let mut detected: BTreeSet<StationId> = BTreeSet::new();
    let mut pick_p: BTreeMap<StationId, Epoch> = BTreeMap::new();
    if origin.arrivals.is_empty() {
        for p in &ev.picks {
            detected.insert(p.nslc.station_id());
            if p.phase == Phase::P {
                pick_p.entry(p.nslc.station_id()).or_insert(p.time);
            }
        }
    } else {
        for a in origin.arrivals.iter().filter(|a| a.used) {
            let sid = a.nslc.station_id();
            detected.insert(sid.clone());
            if a.phase == Some(Phase::P) {
                let t = ev
                    .picks
                    .get(a.pick_index)
                    .filter(|p| p.phase == Phase::P && p.nslc.station_id() == sid)
                    .or_else(|| {
                        ev.picks
                            .iter()
                            .find(|p| p.phase == Phase::P && p.nslc.station_id() == sid)
                    })
                    .map(|p| p.time);
                if let Some(t) = t {
                    pick_p.insert(sid, t);
                }
            }
        }
    }
    let fallback = Homogeneous::new(FALLBACK_VP, FALLBACK_VP / cfg.vp_vs.max(1.0));
    let tt: &dyn TravelTimeModel = input.travel_times.unwrap_or(&fallback);
    let mut groups = group_instruments(
        input.stations,
        input.traces,
        h.time,
        &cfg.borehole_locations,
    );
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let mut sites: Vec<Sta> = Vec::new();
    for s in input.stations.iter().filter(|s| detected.contains(&s.id)) {
        let delta = geo::distance_km(h.lat, h.lon, s.lat, s.lon);
        let r = geo::hypocentral_km(h.lat, h.lon, h.depth_km, s.lat, s.lon, s.elev_km());
        let rcv = receiver(s);
        let pick = pick_p.get(&s.id).copied();
        let (tp, ts) = match input.travel_times {
            Some(m) => match (
                m.travel_time(Phase::P, &src, &rcv),
                m.travel_time(Phase::S, &src, &rcv),
            ) {
                (Some(p), Some(q)) => (h.time + p.time, h.time + q.time),
                _ => continue,
            },
            None => {
                let tp = pick.unwrap_or(h.time + r / FALLBACK_VP);
                (tp, h.time + (tp - h.time) * cfg.vp_vs)
            }
        };
        sites.push(Sta {
            station: s,
            delta,
            r,
            tp,
            ts,
            pick_p: pick,
            until: next_arrival(&h, input.later_events, &rcv, tt),
            instruments: groups.remove(&s.id).unwrap_or_default(),
        });
    }
    sites.sort_by(|a, b| a.delta.total_cmp(&b.delta));

    let mut report = MagnitudeReport::default();
    if let Some(ml_cfg) = &cfg.ml {
        let ml_sites: Vec<MlSite> = sites
            .iter()
            .map(|s| MlSite {
                station: s.station.id.clone(),
                lat: s.station.lat,
                lon: s.station.lon,
                delta_km: s.delta,
                r_km: s.r,
                tp: s.tp,
                ts: s.ts,
                until: s.until,
                instruments: &s.instruments,
            })
            .collect();
        let ml = measure_ml(&ml_sites, h.depth_km, h.lat, ml_cfg);
        if let Some(star) = ml_cfg.star_scale {
            report.ml_star = Some(rescale(&ml.stations, star, h.depth_km, h.lat, ml_cfg));
        }
        report.ml = Some(ml);
    }
    if let Some(mw_cfg) = &cfg.mw {
        let mut c = mw_cfg.clone();
        if c.beta.is_none() {
            c.beta = input.travel_times.and_then(|m| beta_from_model(m, &h));
        }
        let mw_sites: Vec<MwSite> = sites
            .iter()
            .map(|s| MwSite {
                station: s.station.id.clone(),
                instruments: &s.instruments,
                r_km: s.r,
                tp: s.tp,
                ts: s.ts,
                until: s.until,
            })
            .collect();
        report.mw = Some(measure_mw(&mw_sites, &c));
    }
    if let Some(pd_cfg) = &cfg.mpd {
        let pd_sites: Vec<PdSite> = sites
            .iter()
            .filter_map(|s| {
                Some(PdSite {
                    station: s.station.id.clone(),
                    instruments: &s.instruments,
                    r_km: s.r,
                    tp: s.pick_p?,
                    ts: Some(s.ts),
                    until: s.until,
                    picked: true,
                })
            })
            .collect();
        report.mpd = Some(measure_pd(&pd_sites, pd_cfg));
    }
    if let Some(md_cfg) = &cfg.md {
        let md_sites: Vec<MdSite> = sites
            .iter()
            .map(|s| MdSite {
                station: s.station.id.clone(),
                instruments: &s.instruments,
                delta_km: s.delta,
                tp: s.pick_p.unwrap_or(s.tp),
            })
            .collect();
        report.md = Some(measure_md(&md_sites, h.depth_km, md_cfg));
    }
    if let Some(mj_cfg) = &cfg.mj {
        let mj_sites: Vec<MjSite> = sites
            .iter()
            .map(|s| MjSite {
                station: s.station.id.clone(),
                instruments: &s.instruments,
                delta_km: s.delta,
                tp: s.tp,
                ts: s.ts,
                until: s.until,
            })
            .collect();
        report.mj = Some(measure_mj(&mj_sites, &h, mj_cfg));
    }
    let tele = measure_all(input, cfg);
    report.mb = tele.mb;
    report.mb_bb = tele.mb_bb;
    report.ms_20 = tele.ms_20;
    report.ms_bb = tele.ms_bb;
    report.mwp = tele.mwp;
    report.mwpd = tele.mwpd;
    report
}

/// Computes every configured magnitude plus optional CMT (`Mw*`) when a
/// Green's-function store is provided.
pub fn compute_report_with_cmt(
    input: &MagnitudeInput,
    cfg: &MagnitudeConfig,
    gf_store: Option<&GfStore>,
) -> MagnitudeReport {
    let mut report = compute_report(input, cfg);
    if let Some(store) = gf_store {
        let mw_val = report.mw.as_ref().map_or(f64::NAN, |r| r.mw);
        let ml_val = report.ml.as_ref().map_or(f64::NAN, |r| r.ml);
        let mpd_val = report.mpd.as_ref().map_or(f64::NAN, |r| r.m);
        let refs = [("Mw", mw_val), ("ML", ml_val), ("Mpd", mpd_val)];
        match measure_cmt_diagnosed(store, input, &cfg.borehole_locations, &refs) {
            Ok(cmt) => report.cmt = Some(cmt),
            Err(fail) => report.cmt_failure = Some(fail),
        }
    } else {
        report.cmt_failure = Some(CmtFailure {
            reason: "no_gf".into(),
            detail: None,
            n_valid: 0,
            min_stations: 3,
        });
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::md::{CodaFailure, MdWithheld};
    use crate::mw::MwStation;
    use crate::qualifier::BoundReason;
    use qn_core::{ChannelInfo, Nslc, Origin, Pick, ResponseUnits};

    fn classify(skipped: &[&str]) -> String {
        let skipped: Vec<String> = skipped.iter().map(|s| s.to_string()).collect();
        classify_skip_reason(&skipped, true).to_string()
    }

    /// Only the reason after `ID: ` is read; a station named like a reason
    /// does not count as one.
    #[test]
    fn skip_reasons_classify_the_reason_part() {
        assert_eq!(classify(&["TW.GAPS: SNR 1.2"]), "low_snr");
        assert_eq!(classify(&["CLIPPED.10.HH: no RESP epoch"]), "no_response");
        assert_eq!(classify(&["A.10.HH: clipped"]), "clipped");
        assert_eq!(
            classify(&["A.10.HH: wave: HHN missing"]),
            "missing_horizontal"
        );
        assert_eq!(classify(&["A.10.HH: band above noise 2 bins"]), "low_snr");
        assert_eq!(classify(&["TW.A: something else"]), "too_few_stations");
        assert_eq!(classify_skip_reason(&[], true), "too_few_stations");
        assert_eq!(
            classify_skip_reason(&["TW.A: SNR 1.0".to_string()], false),
            "no_waveforms"
        );
    }

    /// Gaps, a next event, a short P window and horizontals of different
    /// sampling rates are an insufficient waveform, whichever magnitude says it; a triggered record starting
    /// too close to P, and one ending before the signal or coda does, say
    /// which; short-period sensors are no broadband.
    #[test]
    fn record_reasons_are_classified() {
        for why in [
            CodaFailure::Gaps.reason(),
            CodaFailure::TooLong.reason(),
            "2 segments (gaps)",
            "gaps or short record",
            "next event arrives with S",
            "P window 0.5 s",
            "N and E sampling rates differ",
        ] {
            assert_eq!(
                classify(&[&format!("TW.A: {why}")]),
                "insufficient_waveform",
                "{why}"
            );
        }
        for why in [
            CodaFailure::NoNoiseWindow.reason(),
            "record starts 8.0 s before P (needs 22 s)",
            "record starts 3.0 s after P (needs 2 s)",
            "record starts after the peak",
            "record starts after the signal window",
        ] {
            assert_eq!(
                classify(&[&format!("TW.A: {why}")]),
                "record_starts_late",
                "{why}"
            );
        }
        for why in [
            CodaFailure::CodaNotEnded.reason(),
            "record ends before the signal window",
            "record ends before the peak",
            "record ends before S",
        ] {
            assert_eq!(
                classify(&[&format!("TW.A: {why}")]),
                "record_ends_early",
                "{why}"
            );
        }
        assert_eq!(classify(&["A..EH: short-period sensor"]), "no_broadband");
        assert_eq!(
            classify(&[&format!("TW.A: {}", CodaFailure::NoSignal.reason())]),
            "low_snr"
        );
        // The commonest wins: two late starts over one early end.
        assert_eq!(
            classify(&[
                "TW.A: record starts 8.0 s before P (needs 22 s)",
                "TW.B: record starts 1.0 s after P (needs 22 s)",
                "TW.C: record ends before the signal window",
            ]),
            "record_starts_late"
        );
    }

    /// Each magnitude's detail: the lead before P it needs (ML 22 s, Md
    /// 11 s, Mpd 2 s, Mw 2.5 s), what an early end cut off (Md `coda`, Mj
    /// `peak`).
    #[test]
    fn record_details_name_what_each_magnitude_needs() {
        let cfg = MagnitudeConfig::default();
        let late = |sta: &str| format!("{sta}: record starts 8.0 s before P (needs 22 s)");
        let ml = |skipped: Vec<String>| MlResult {
            ml: f64::NAN,
            sd: f64::NAN,
            n: 0,
            stations: vec![],
            skipped,
        };
        let report = MagnitudeReport {
            ml: Some(ml(vec![late("A..HN"), late("B..HN")])),
            ml_star: Some(ml(vec![])),
            mw: Some(MwResult {
                skipped: vec!["A..HN: no noise window before P".into()],
                ..MwResult::empty()
            }),
            mpd: Some(PdResult {
                m: f64::NAN,
                n: 0,
                stations: vec![],
                skipped: vec![late("A..HN")],
            }),
            md: Some(MdResult {
                md: f64::NAN,
                sd: f64::NAN,
                n: 0,
                stations: vec![],
                skipped: vec![
                    "JP.A: short record: coda not ended".into(),
                    "JP.B: short record: coda not ended".into(),
                    "JP.C: no noise window before P".into(),
                ],
                record_limited: 2,
                withheld: None,
            }),
            mj: Some(MjResult {
                mj: f64::NAN,
                sd: f64::NAN,
                n: 0,
                stations: vec![],
                skipped: vec!["A..HN: record ends before the peak".into()],
                record_limited: 1,
                period: 5.0,
                out_of_region: false,
                deep_source: false,
            }),
            ..Default::default()
        };
        let d = report.diagnostics(&cfg, false, true);
        let by = |t: &str| {
            d.iter()
                .find(|d| d.mag_type == t)
                .map(|d| (d.reason.as_str(), d.detail.as_deref()))
        };
        assert_eq!(by("ML"), Some(("record_starts_late", Some("22 s"))));
        assert_eq!(by("ML*"), Some(("record_starts_late", Some("22 s"))));
        assert_eq!(by("Mw"), Some(("record_starts_late", Some("2.5 s"))));
        assert_eq!(by("Mpd"), Some(("record_starts_late", Some("2 s"))));
        assert_eq!(by("Md"), Some(("record_ends_early", Some("coda"))));
        assert_eq!(by("Mj"), Some(("record_ends_early", Some("peak"))));
        let mut late_mj = report.clone();
        if let Some(mj) = late_mj.mj.as_mut() {
            mj.skipped = vec!["A..HN: record starts after the peak".into()];
        }
        let d = late_mj.diagnostics(&cfg, false, true);
        let mj = d.iter().find(|d| d.mag_type == "Mj").unwrap();
        assert_eq!(
            (mj.reason.as_str(), mj.detail.as_deref()),
            ("record_starts_late", None)
        );
    }

    /// `beyond N km` is out of range when every station is; any station in
    /// range that failed says more, however many lie beyond (the
    /// 2026-12-18 M7.1: 178 JMA stations beyond 300 km, the 15 within on
    /// records starting too late for ML).
    #[test]
    fn far_stations_are_out_of_range() {
        assert_eq!(
            classify(&["TW.A: beyond 150 km", "TW.B: beyond 150 km"]),
            "out_of_range"
        );
        assert_eq!(
            classify(&[
                "TW.A: beyond 150 km",
                "TW.B: beyond 150 km",
                "B.10.HH: SNR 1.0"
            ]),
            "low_snr"
        );
        assert_eq!(
            classify(&[
                "JP.A: beyond 300 km",
                "JP.B: beyond 300 km",
                "JP.C: beyond 300 km",
                "C..HN: record starts 12.0 s before P (needs 22 s)"
            ]),
            "record_starts_late"
        );
        assert_eq!(
            classify(&["TW.A: beyond 150 km", "TW.B: something else"]),
            "too_few_stations"
        );
        let needs = Needs {
            limit_km: 150.0,
            lead_s: None,
            cut: None,
        };
        let detail = reason_detail("out_of_range", &needs);
        assert_eq!(detail.as_deref(), Some("≤150 km"));
        assert_eq!(reason_detail("low_snr", &needs), None);
    }

    /// Stations 400 km away: every magnitude says out of range, with its
    /// own limit (ML and Md epicentral 300 km, Mw and Mpd hypocentral 150).
    #[test]
    fn diagnostics_give_the_distance_limit() {
        let t0 = 1_700_000_000.0;
        let mut ev = Event {
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: t0,
                    lat: 23.8,
                    lon: 121.0,
                    depth_km: 12.0,
                },
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut stations = Vec::new();
        let mut traces = Vec::new();
        for (k, lat) in [27.4, 27.5, 27.6].iter().enumerate() {
            let sta = format!("FAR{k}");
            let mut st = Station::new("TW", &sta, *lat, 121.0, 0.0);
            for cha in ["HHZ", "HHN", "HHE"] {
                st.channels.push(ChannelInfo {
                    cha: cha.into(),
                    rate: 100.0,
                    sensitivity: Some(1.0e9),
                    units: ResponseUnits::default(),
                    ..Default::default()
                });
                traces.push(Trace::new(
                    Nslc::new("TW", &sta, "", cha),
                    t0 - 30.0,
                    100.0,
                    vec![0.0; 30_000],
                ));
            }
            ev.picks.push(Pick::manual(
                Nslc::new("TW", &sta, "", "HHZ"),
                Phase::P,
                t0 + 60.0,
            ));
            stations.push(st);
        }
        let cfg = MagnitudeConfig::default();
        let input = MagnitudeInput {
            event: &ev,
            stations: &stations,
            traces: &traces,
            travel_times: None,
            later_events: &[],
        };
        let report = compute_report(&input, &cfg);
        let diags = report.diagnostics(&cfg, false, true);
        let by_type = |t: &str| {
            diags
                .iter()
                .find(|d| d.mag_type == t)
                .map(|d| (d.reason.as_str(), d.detail.as_deref()))
        };
        assert_eq!(by_type("ML"), Some(("out_of_range", Some("≤300 km"))));
        assert_eq!(by_type("ML*"), Some(("out_of_range", Some("≤300 km"))));
        assert_eq!(by_type("Mw"), Some(("out_of_range", Some("≤150 km"))));
        assert_eq!(by_type("Mpd"), Some(("out_of_range", Some("≤150 km"))));
        assert_eq!(by_type("Md"), Some(("out_of_range", Some("≤300 km"))));
    }

    fn report_of(ml: f64, ml_star: f64, mw: (f64, f64, f64), mpd: f64) -> MagnitudeReport {
        let result = |v: f64| MlResult {
            ml: v,
            sd: f64::NAN,
            n: 2,
            stations: vec![],
            skipped: vec![],
        };
        MagnitudeReport {
            ml: Some(result(ml)),
            ml_star: Some(result(ml_star)),
            mw: Some(MwResult {
                mw: mw.0,
                mw_spectral: mw.1,
                m0: f64::NAN,
                fc: mw.2,
                beta_km_s: 3.5,
                f_min: 0.2,
                n: 1,
                stations: vec![MwStation {
                    station: StationId::new("TW", "A"),
                    instrument: "A.10.HN".into(),
                    r_km: 120.0,
                    omega0: 1e-3,
                    t_star: 0.1,
                    mw: mw.0,
                    f_lo: 0.32,
                    f_hi: 5.0,
                    window_s: 20.0,
                }],
                skipped: vec![],
            }),
            mpd: Some(PdResult {
                m: mpd,
                n: 3,
                stations: vec![],
                skipped: vec![],
            }),
            ..Default::default()
        }
    }

    /// The flags of the 2026-12-18 M7.1 Hokkaido event as the app measured
    /// it (Mw 6.58 from a spectral 6.22, corner 0.397 Hz; Mpd 6.30), with an
    /// ML of 6.7 and ML* of 6.2 added: every one is a lower bound but ML*,
    /// and outside Taiwan both ML scales are out of region.
    #[test]
    fn qualifiers_flag_saturated_and_out_of_region_magnitudes() {
        let cfg = MagnitudeConfig::default();
        let report = report_of(6.7, 6.2, (6.58, 6.22, 0.397), 6.3);
        let q = report.qualifiers(&cfg, false);
        let by = |t: &str| q.iter().find(|q| q.mag_type == t).cloned();
        let ml = by("ML").unwrap();
        assert!(ml.lower_bound && ml.out_of_region);
        assert_eq!(ml.bound_reason, Some(BoundReason::MlSaturation));
        let star = by("ML*").unwrap();
        assert!(!star.lower_bound && star.out_of_region);
        assert_eq!(
            by("Mw").unwrap().bound_reason,
            Some(BoundReason::SpectralSaturation)
        );
        assert_eq!(
            by("Mpd").unwrap().bound_reason,
            Some(BoundReason::PdSaturation)
        );
        assert!(by("Mpd").unwrap().lower_bound && !by("Mpd").unwrap().out_of_region);
        // Inside Taiwan the unflagged ML* is left out.
        let q = report.qualifiers(&cfg, true);
        let types: Vec<&str> = q.iter().map(|q| q.mag_type.as_str()).collect();
        assert_eq!(types, ["ML", "Mw", "Mpd"]);
        assert!(q.iter().all(|q| !q.out_of_region));
        // A small Taiwan event has no flags; a missing magnitude none either.
        let small = report_of(3.0, 3.1, (3.2, 3.2, 4.35), f64::NAN);
        assert!(small.qualifiers(&cfg, true).is_empty());
        let q = small.qualifiers(&cfg, false);
        let types: Vec<&str> = q.iter().map(|q| q.mag_type.as_str()).collect();
        assert_eq!(types, ["ML", "ML*"]);
    }

    /// A withheld Md is diagnosed as saturated with the reason's code, not
    /// as missing stations.
    #[test]
    fn withheld_md_is_diagnosed_as_saturated() {
        let cfg = MagnitudeConfig::default();
        for (w, code) in [
            (MdWithheld::AboveLimit { md: 4.8 }, "above_limit"),
            (
                MdWithheld::RecordLimited {
                    limited: 2,
                    measured: 2,
                },
                "record_limited",
            ),
        ] {
            let report = MagnitudeReport {
                md: Some(MdResult {
                    md: f64::NAN,
                    sd: f64::NAN,
                    n: 2,
                    stations: vec![],
                    skipped: vec![],
                    record_limited: 2,
                    withheld: Some(w),
                }),
                ..Default::default()
            };
            assert!(report.magnitudes().is_empty());
            let d = report.diagnostics(&cfg, false, true);
            let md = d.iter().find(|d| d.mag_type == "Md").unwrap();
            assert_eq!(md.reason, "saturated");
            assert_eq!(md.detail.as_deref(), Some(code));
            assert_eq!(md.n_valid, 2);
        }
    }

    #[test]
    fn diagnostics_explain_missing_responses_and_gf() {
        let t0 = 1_700_000_000.0;
        let mut ev = Event {
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: t0,
                    lat: 23.8,
                    lon: 121.0,
                    depth_km: 12.0,
                },
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut stations = Vec::new();
        let mut traces = Vec::new();
        for (k, lon) in [121.1, 121.2, 121.3].iter().enumerate() {
            let sta = format!("NR{k}");
            let mut st = Station::new("TW", &sta, 23.8, *lon, 0.0);
            // No sensitivity (missing instrument response)
            for cha in ["HHZ", "HHN", "HHE"] {
                st.channels.push(ChannelInfo {
                    cha: cha.into(),
                    rate: 100.0,
                    sensitivity: None,
                    units: ResponseUnits::default(),
                    ..Default::default()
                });
                let data: Vec<f32> = (0..12_000)
                    .map(|i| ((i * 7919 % 101) as f32 - 50.0) * 5.0)
                    .collect();
                traces.push(Trace::new(
                    Nslc::new("TW", &sta, "", cha),
                    t0 - 30.0,
                    100.0,
                    data,
                ));
            }
            ev.picks.push(Pick::manual(
                Nslc::new("TW", &sta, "", "HHZ"),
                Phase::P,
                t0 + 2.0,
            ));
            stations.push(st);
        }
        let cfg = MagnitudeConfig::default();
        let input = MagnitudeInput {
            event: &ev,
            stations: &stations,
            traces: &traces,
            travel_times: None,
            later_events: &[],
        };
        let report = compute_report(&input, &cfg);
        let diags = report.diagnostics(&cfg, false, true);
        let by_type = |t: &str| {
            diags
                .iter()
                .find(|d| d.mag_type == t)
                .map(|d| d.reason.as_str())
        };
        assert_eq!(by_type("ML"), Some("no_response"));
        assert_eq!(by_type("ML*"), Some("no_response"));
        assert_eq!(by_type("Mw"), Some("no_response"));
        assert_eq!(by_type("Mw*"), Some("no_gf"));
        assert_eq!(by_type("Mpd"), Some("no_response"));

        // Mpd is measured from picks: without any it says so, unless there
        // is nothing recorded either.
        let unpicked = Event {
            picks: vec![],
            ..ev.clone()
        };
        let input = MagnitudeInput {
            event: &unpicked,
            ..input
        };
        let report = compute_report(&input, &cfg);
        for (has_traces, reason) in [(true, "no_p_picks"), (false, "no_waveforms")] {
            let diags = report.diagnostics(&cfg, false, has_traces);
            let mpd = diags.iter().find(|d| d.mag_type == "Mpd").unwrap();
            assert_eq!((mpd.reason.as_str(), mpd.n_valid), (reason, 0));
        }
    }
}
