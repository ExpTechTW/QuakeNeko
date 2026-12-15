//! All magnitudes of a located event in one call — gdms-eq's
//! `pipeline.measure`: at the stations whose picks located the event, ML and
//! Mw from predicted P/S windows, Mpd from the P picks, each window ending
//! where the next located event arrives; plus Md when configured.

use crate::cmt::{CmtFailure, CmtResult, GfStore, measure_cmt_diagnosed};
use crate::config::MagnitudeConfig;
use crate::input::{Instrument3C, group_instruments};
use crate::md::{MdResult, MdSite, measure_md};
use crate::ml::{MlResult, MlSite, measure_ml, rescale};
use crate::mw::{MwResult, MwSite, measure_mw};
use crate::pd::{PdResult, PdSite, measure_pd};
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
    /// Magnitude type (`"ML"`, `"ML*"`, `"Mw"`, `"Mw*"`, `"Mpd"`, `"Md"`).
    pub mag_type: String,
    /// Structured reason key for UI localization.
    pub reason: String,
    /// Optional extra detail (e.g. frequency band, distance range, or `Mw*` discrepancy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Qualifying station count before the minimum-station gate.
    pub n_valid: usize,
    /// Minimum stations required for this magnitude.
    pub min_stations: usize,
}

fn classify_skip_reason(skipped: &[String], has_traces: bool, empty_default: &str) -> String {
    if !has_traces {
        return "no_waveforms".into();
    }
    if skipped.is_empty() {
        return empty_default.into();
    }
    let mut no_resp = 0usize;
    let mut missing_h = 0usize;
    let mut clipped = 0usize;
    let mut waveform = 0usize;
    let mut low_snr = 0usize;
    for s in skipped {
        let lower = s.to_ascii_lowercase();
        if lower.contains("no resp") || lower.contains("resp input unit") {
            no_resp += 1;
        } else if lower.contains("missing")
            && (lower.contains("n ") || lower.contains("e ") || lower.contains("wave:"))
        {
            missing_h += 1;
        } else if lower.contains("clipped") {
            clipped += 1;
        } else if lower.contains("gaps")
            || lower.contains("does not cover")
            || lower.contains("short record")
            || lower.contains("no noise window")
            || lower.contains("next event")
            || lower.contains("p window")
        {
            waveform += 1;
        } else if lower.contains("snr")
            || lower.contains("band above noise")
            || lower.contains("no signal")
            || lower.contains("no coda duration")
        {
            low_snr += 1;
        }
    }
    let best = [
        (no_resp, "no_response"),
        (missing_h, "missing_horizontal"),
        (clipped, "clipped"),
        (waveform, "insufficient_waveform"),
        (low_snr, "low_snr"),
    ]
    .into_iter()
    .max_by_key(|(count, _)| *count);
    match best {
        Some((count, code)) if count > 0 => code.into(),
        _ => "too_few_stations".into(),
    }
}

/// What [`compute_all`] reads.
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
}

impl MagnitudeReport {
    /// The network magnitudes that could be determined, in gdms-eq's order:
    /// `ML`, `ML*`, `Mw`, `Mw*`, `Mpd`, `Md`.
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
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The CMT focal mechanism / centroid solution, when `Mw*` succeeded.
    pub fn cmt_solution(&self) -> Option<CmtSolution> {
        self.cmt.as_ref().map(CmtResult::to_solution)
    }

    /// Diagnostics for every configured magnitude (`ML`, `ML*`, `Mw`, `Mw*`,
    /// `Mpd`, `Md`) that could not be determined, explaining why.
    pub fn diagnostics(
        &self,
        cfg: &MagnitudeConfig,
        has_gf: bool,
        has_traces: bool,
    ) -> Vec<MagnitudeDiagnostic> {
        let mut out = Vec::new();
        let ml_reason = if let Some(ml_cfg) = &cfg.ml {
            let ml_min = ml_cfg.min_stations.max(1);
            let ml_ok = self
                .ml
                .as_ref()
                .and_then(|r| r.to_magnitude_as(MagType::ML))
                .is_some();
            let reason = if !ml_ok {
                let (n_valid, skipped) = self
                    .ml
                    .as_ref()
                    .map_or((0, &[][..]), |r| (r.n, r.skipped.as_slice()));
                let r = classify_skip_reason(skipped, has_traces, "too_few_stations");
                out.push(MagnitudeDiagnostic {
                    mag_type: "ML".into(),
                    reason: r.clone(),
                    detail: None,
                    n_valid,
                    min_stations: ml_min,
                });
                Some((r, n_valid, ml_min))
            } else {
                None
            };
            if ml_cfg.star_scale.is_some()
                && self
                    .ml_star
                    .as_ref()
                    .and_then(|r| r.to_magnitude_as(MagType::MlStar))
                    .is_none()
            {
                let (r, n_valid, min_s) = reason.clone().unwrap_or_else(|| {
                    let (n, skipped) = self
                        .ml_star
                        .as_ref()
                        .map_or((0, &[][..]), |r| (r.n, r.skipped.as_slice()));
                    (
                        classify_skip_reason(skipped, has_traces, "too_few_stations"),
                        n,
                        ml_min,
                    )
                });
                out.push(MagnitudeDiagnostic {
                    mag_type: "ML*".into(),
                    reason: r,
                    detail: None,
                    n_valid,
                    min_stations: min_s,
                });
            }
            reason.map(|(r, _, _)| r)
        } else {
            None
        };

        let mw_reason = if let Some(mw_cfg) = &cfg.mw {
            let mw_min = mw_cfg.min_stations.max(1);
            if self.mw.as_ref().and_then(MwResult::to_magnitude).is_none() {
                let (n_valid, skipped) = self
                    .mw
                    .as_ref()
                    .map_or((0, &[][..]), |r| (r.n, r.skipped.as_slice()));
                let r = classify_skip_reason(skipped, has_traces, "too_few_stations");
                out.push(MagnitudeDiagnostic {
                    mag_type: "Mw".into(),
                    reason: r.clone(),
                    detail: None,
                    n_valid,
                    min_stations: mw_min,
                });
                Some(r)
            } else {
                None
            }
        } else {
            None
        };

        if self
            .cmt
            .as_ref()
            .and_then(CmtResult::to_magnitude)
            .is_none()
        {
            if let Some(fail) = &self.cmt_failure {
                out.push(MagnitudeDiagnostic {
                    mag_type: "Mw*".into(),
                    reason: fail.reason.clone(),
                    detail: fail.detail.clone(),
                    n_valid: fail.n_valid,
                    min_stations: fail.min_stations,
                });
            } else {
                let reason = if !has_gf {
                    "no_gf".to_string()
                } else if !has_traces {
                    "no_waveforms".to_string()
                } else if mw_reason.as_deref() == Some("no_response")
                    || ml_reason.as_deref() == Some("no_response")
                {
                    "no_response".to_string()
                } else if mw_reason.as_deref() == Some("missing_horizontal")
                    || ml_reason.as_deref() == Some("missing_horizontal")
                {
                    "missing_broadband_3c".to_string()
                } else {
                    "inversion_failed".to_string()
                };
                out.push(MagnitudeDiagnostic {
                    mag_type: "Mw*".into(),
                    reason,
                    detail: None,
                    n_valid: 0,
                    min_stations: 3,
                });
            }
        }

        if let Some(pd_cfg) = &cfg.mpd {
            let pd_min = pd_cfg.min_stations.max(1);
            if self.mpd.as_ref().and_then(PdResult::to_magnitude).is_none() {
                let (n_valid, skipped, had_sites) =
                    self.mpd.as_ref().map_or((0, &[][..], false), |r| {
                        (
                            r.n,
                            r.skipped.as_slice(),
                            !r.stations.is_empty() || !r.skipped.is_empty(),
                        )
                    });
                let empty_default = if had_sites {
                    "too_few_stations"
                } else {
                    "no_p_picks"
                };
                let r = classify_skip_reason(skipped, has_traces, empty_default);
                out.push(MagnitudeDiagnostic {
                    mag_type: "Mpd".into(),
                    reason: r,
                    detail: None,
                    n_valid,
                    min_stations: pd_min,
                });
            }
        }

        if let Some(md_cfg) = &cfg.md {
            let md_min = md_cfg.min_stations.max(1);
            if self.md.as_ref().and_then(MdResult::to_magnitude).is_none() {
                let (n_valid, skipped) = self
                    .md
                    .as_ref()
                    .map_or((0, &[][..]), |r| (r.n, r.skipped.as_slice()));
                let r = classify_skip_reason(skipped, has_traces, "too_few_stations");
                out.push(MagnitudeDiagnostic {
                    mag_type: "Md".into(),
                    reason: r,
                    detail: None,
                    n_valid,
                    min_stations: md_min,
                });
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

fn receiver(s: &Station) -> Receiver {
    Receiver {
        id: s.id.to_string(),
        lat: s.lat,
        lon: s.lon,
        elev_km: s.elev_km(),
    }
}

/// gdms-eq `nextArrival`: when the first event after `origin` (within two
/// minutes) reaches the station, less 1 s.
fn next_arrival(
    origin: &Hypocenter,
    later: &[Hypocenter],
    s: &Station,
    tt: &dyn TravelTimeModel,
) -> Option<Epoch> {
    let rcv = receiver(s);
    later
        .iter()
        .filter(|h| h.time > origin.time && h.time - origin.time <= 120.0)
        .filter_map(|h| {
            let src = Source {
                lat: h.lat,
                lon: h.lon,
                depth_km: h.depth_km,
            };
            tt.travel_time(Phase::P, &src, &rcv)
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
        let r = delta.hypot(h.depth_km + s.elev_km());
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
            until: next_arrival(&h, input.later_events, s, tt),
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
                instruments: s.instruments.clone(),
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
                instruments: s.instruments.clone(),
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
                    instruments: s.instruments.clone(),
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
                instruments: s.instruments.clone(),
                delta_km: s.delta,
                tp: s.pick_p.unwrap_or(s.tp),
            })
            .collect();
        report.md = Some(measure_md(&md_sites, h.depth_km, md_cfg));
    }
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

/// Every configured magnitude that could be determined for the event, in
/// the order ML, ML*, Mw, Mw*, Mpd, Md ([`MagnitudeReport::magnitudes`]). Empty when
/// the event has no origin.
pub fn compute_all(input: &MagnitudeInput, cfg: &MagnitudeConfig) -> Vec<Magnitude> {
    compute_report(input, cfg).magnitudes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{ChannelInfo, Nslc, Origin, Pick, ResponseUnits};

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
    }
}
