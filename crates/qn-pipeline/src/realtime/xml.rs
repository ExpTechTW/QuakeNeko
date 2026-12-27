//! Professional QuakeML 1.2 (BED) + QuakeNeko revision-bulletin XML reader
//! and writer for automatic monitor events.
//!
//! Every file is a valid QuakeML 1.2 document (`xmlns="http://quakeml.org/xmlns/bed/1.2"`)
//! readable by ObsPy / SeisComP / USGS tooling, enriched under the
//! `qn` namespace (`http://quakeneko.exptech.dev/xmlns/quakeneko/1.0`) with:
//! - Full revision bulletin (`初報` / `更正報` / `最終報` / `撤銷報`) and
//!   per-revision deltas (origin time, epicentre shift km, depth shift km,
//!   magnitude shift, RMS / station / pick deltas);
//! - Standard QuakeML multi-`<origin>` history for earlier revisions alongside
//!   the preferred current `<origin>` and `<magnitude>`;
//! - Full pick, arrival, quality (HYPO71 A–D, fit, geometry), uncertainty, and
//!   station magnitude / contribution details with lossless round-trip.

use std::fmt::Write as _;
use std::str::FromStr;

use qn_core::{
    Arrival, CmtSolution, DepthSource, Detection, Epoch, Event, Hypocenter, MagType, Magnitude,
    Nslc, Onset, Origin, Phase, Pick, PickSource, PlaneWave, Polarity, StationId, StationMagnitude,
    geo, time,
};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event as XmlEvent};

use super::{AutoEvent, EventStatus, ReportKind, RevisionRecord};
use crate::error::{PipelineError, Result};
use crate::quakeml::{depth_type, esc, mag_type, quantity, rid, simple};

const QUAKEML_NS: &str = "http://quakeml.org/xmlns/quakeml/1.2";
const BED_NS: &str = "http://quakeml.org/xmlns/bed/1.2";
const QN_NS: &str = "http://quakeneko.exptech.dev/xmlns/quakeneko/1.0";
const TAIPEI_OFFSET_S: f64 = 8.0 * 3600.0;

/// ISO 8601 UTC with microsecond precision.
fn iso_utc(t: Epoch) -> String {
    if !t.is_finite() {
        return String::new();
    }
    let us = (t * 1e6).round() as i64;
    let (s, f) = (us.div_euclid(1_000_000), us.rem_euclid(1_000_000));
    format!("{}.{f:06}Z", time::format(s as f64, "%Y-%m-%dT%H:%M:%S"))
}

/// ISO 8601 UTC+8 (Taiwan local time) with millisecond precision.
fn iso_local(t: Epoch) -> String {
    if !t.is_finite() {
        return String::new();
    }
    let ms = ((t + TAIPEI_OFFSET_S) * 1e3).round() as i64;
    let (s, f) = (ms.div_euclid(1_000), ms.rem_euclid(1_000));
    format!(
        "{}.{f:03}+08:00",
        time::format(s as f64, "%Y-%m-%dT%H:%M:%S")
    )
}

fn fmt_f64(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "NaN".into()
    }
}

fn status_str(s: EventStatus) -> &'static str {
    match s {
        EventStatus::Open => "open",
        EventStatus::Final => "final",
        EventStatus::Withdrawn => "withdrawn",
    }
}

fn parse_status(s: &str) -> Option<EventStatus> {
    match s.trim() {
        "open" => Some(EventStatus::Open),
        "final" => Some(EventStatus::Final),
        "withdrawn" => Some(EventStatus::Withdrawn),
        _ => None,
    }
}

fn report_kind_str(k: ReportKind) -> &'static str {
    match k {
        ReportKind::Initial => "initial",
        ReportKind::Update => "update",
        ReportKind::Final => "final",
        ReportKind::Withdrawn => "withdrawn",
    }
}

fn report_kind_label(k: ReportKind) -> &'static str {
    match k {
        ReportKind::Initial => "初報",
        ReportKind::Update => "更正報",
        ReportKind::Final => "最終報",
        ReportKind::Withdrawn => "撤銷報",
    }
}

fn parse_report_kind(s: &str) -> Option<ReportKind> {
    match s.trim() {
        "initial" => Some(ReportKind::Initial),
        "update" => Some(ReportKind::Update),
        "final" => Some(ReportKind::Final),
        "withdrawn" => Some(ReportKind::Withdrawn),
        _ => None,
    }
}

fn parse_mag_type(s: &str) -> Option<MagType> {
    match s.trim() {
        "ML" => Some(MagType::ML),
        "ML*" => Some(MagType::MlStar),
        "Md" => Some(MagType::Md),
        "Mw" => Some(MagType::Mw),
        "Mw*" => Some(MagType::MwStar),
        "Mpd" => Some(MagType::Mpd),
        "Mj" => Some(MagType::Mj),
        "mb" => Some(MagType::Mb),
        "mB_BB" => Some(MagType::MbBb),
        "Ms_20" => Some(MagType::Ms20),
        "Ms_BB" => Some(MagType::MsBb),
        "Mwp" => Some(MagType::Mwp),
        "Mwpd" => Some(MagType::Mwpd),
        "Mww" => Some(MagType::Mww),
        _ => None,
    }
}

fn parse_phase(s: &str) -> Option<Phase> {
    match s.trim() {
        "P" | "p" => Some(Phase::P),
        "S" | "s" => Some(Phase::S),
        _ => None,
    }
}

fn source_str(s: &PickSource) -> String {
    match s {
        PickSource::Manual => "manual".into(),
        PickSource::Ml(name) => format!("ml:{name}"),
    }
}

fn parse_source(s: &str) -> PickSource {
    match s.trim() {
        "manual" => PickSource::Manual,
        other => {
            if let Some(name) = other.strip_prefix("ml:") {
                PickSource::Ml(name.to_string())
            } else {
                PickSource::Ml(other.to_string())
            }
        }
    }
}

/// The headline magnitude of a report ([`crate::magnitude::headline_magnitude`]).
fn preferred_mag_value(mags: &[Magnitude], origin: &Origin) -> Option<(MagType, f64)> {
    crate::magnitude::headline_magnitude(mags, Some(&origin.hypo), &[])
        .map(|m| (m.mag_type, m.value))
}

fn attr_opt_f64(out: &mut String, name: &str, v: f64) {
    if v.is_finite() {
        let _ = write!(out, " {name}=\"{v}\"");
    }
}

fn attr_quality_char(out: &mut String, name: &str, c: char) {
    if c.is_ascii_alphabetic() {
        let _ = write!(out, " {name}=\"{c}\"");
    }
}

struct OriginXmlCtx<'a> {
    base: &'a str,
    origin_id: &'a str,
    picks: &'a [Pick],
    status: EventStatus,
    version_label: &'a str,
    reported_at: Epoch,
    include_arrivals: bool,
}

fn write_origin_xml(out: &mut String, o: &Origin, ctx: &OriginXmlCtx<'_>) {
    let OriginXmlCtx {
        base,
        origin_id,
        picks,
        status,
        version_label,
        reported_at,
        include_arrivals,
    } = *ctx;
    let h = &o.hypo;
    let km_deg = geo::KM_PER_DEG;

    let _ = writeln!(out, "{I1}<origin publicID=\"{origin_id}\">");
    if h.time.is_finite() {
        let _ = writeln!(
            out,
            "{I2}<time><value>{}</value><qn:epoch>{}</qn:epoch></time>",
            iso_utc(h.time),
            fmt_f64(h.time)
        );
    }
    quantity(out, I2, "latitude", h.lat, None);
    quantity(out, I2, "longitude", h.lon, None);
    quantity(
        out,
        I2,
        "depth",
        h.depth_km * 1000.0,
        o.erz_km.is_finite().then_some(o.erz_km * 1000.0),
    );
    if h.depth_km.is_finite() {
        simple(out, I2, "qn:depthKm", fmt_f64(h.depth_km));
    }
    simple(out, I2, "depthType", depth_type(o));
    simple(out, I2, "qn:depthSource", o.depth_source);
    let method = if o.method.is_empty() {
        "hypo71_geiger".to_string()
    } else {
        rid(&o.method)
    };
    let method = format!("smi:local/quakeneko/method/{method}");
    simple(out, I2, "methodID", method);
    let _ = write!(
        out,
        "{I2}<qn:solver converged=\"{}\" iterations=\"{}\"",
        o.converged, o.iterations
    );
    if !o.method.is_empty() {
        let _ = write!(out, " method=\"{}\"", esc(&o.method));
    }
    let _ = writeln!(out, "/>");
    if !o.velocity_model.is_empty() {
        simple(
            out,
            I2,
            "earthModelID",
            format!("smi:local/quakeneko/model/{}", rid(&o.velocity_model)),
        );
        simple(out, I2, "qn:velocityModel", &o.velocity_model);
    }

    let _ = writeln!(out, "{I2}<quality>");
    let mut stations: Vec<(&str, &str)> = Vec::new();
    let mut dists: Vec<f64> = Vec::new();
    if include_arrivals {
        let of = o.arrivals.iter().map(|a| &a.nslc);
        stations.extend(of.map(|n| (n.net.as_str(), n.sta.as_str())));
        stations.sort_unstable();
        stations.dedup();
        let used = o.arrivals.iter().filter(|a| a.used);
        dists.extend(used.map(|a| a.distance_km).filter(|d| d.is_finite()));
        dists.sort_by(f64::total_cmp);
        simple(out, I3, "associatedPhaseCount", o.arrivals.len());
    }
    simple(out, I3, "usedPhaseCount", o.n_phases());
    if include_arrivals {
        simple(out, I3, "associatedStationCount", stations.len());
    }
    simple(out, I3, "usedStationCount", o.n_stations);
    if o.rms.is_finite() {
        simple(out, I3, "standardError", fmt_f64(o.rms));
    }
    if o.gap_deg.is_finite() {
        simple(out, I3, "azimuthalGap", fmt_f64(o.gap_deg));
    }
    if o.dmin_km.is_finite() {
        simple(out, I3, "minimumDistance", fmt_f64(o.dmin_km / km_deg));
        simple(out, I3, "qn:dminKm", fmt_f64(o.dmin_km));
    }
    if let Some(&dmax) = dists.last() {
        let median = dists[dists.len() / 2];
        simple(out, I3, "maximumDistance", fmt_f64(dmax / km_deg));
        simple(out, I3, "medianDistance", fmt_f64(median / km_deg));
    }
    simple(out, I3, "qn:nP", o.n_p);
    simple(out, I3, "qn:nS", o.n_s);
    if o.quality.is_ascii_alphabetic() {
        simple(out, I3, "qn:hypo71Quality", o.quality);
    }
    if o.quality_fit.is_ascii_alphabetic() {
        simple(out, I3, "qn:qualityFit", o.quality_fit);
    }
    if o.quality_geometry.is_ascii_alphabetic() {
        simple(out, I3, "qn:qualityGeometry", o.quality_geometry);
    }
    let _ = writeln!(out, "{I2}</quality>");

    if o.erh_km.is_finite() || o.erz_km.is_finite() {
        let _ = writeln!(out, "{I2}<originUncertainty>");
        if o.erh_km.is_finite() {
            simple(out, I3, "horizontalUncertainty", fmt_f64(o.erh_km * 1000.0));
            simple(out, I3, "preferredDescription", "horizontal uncertainty");
            simple(out, I3, "qn:erhKm", fmt_f64(o.erh_km));
        }
        if o.erz_km.is_finite() {
            simple(out, I3, "qn:erzKm", fmt_f64(o.erz_km));
        }
        let _ = writeln!(out, "{I2}</originUncertainty>");
    }

    let manual = picks.iter().any(|p| p.source == PickSource::Manual);
    simple(
        out,
        I2,
        "evaluationMode",
        if manual { "manual" } else { "automatic" },
    );
    simple(
        out,
        I2,
        "evaluationStatus",
        match status {
            EventStatus::Open => "preliminary",
            EventStatus::Final => "final",
            EventStatus::Withdrawn => "rejected",
        },
    );
    let _ = writeln!(out, "{I2}<creationInfo>");
    simple(out, I3, "agencyID", "QuakeNeko");
    if reported_at.is_finite() {
        simple(out, I3, "creationTime", iso_utc(reported_at));
    }
    simple(out, I3, "version", version_label);
    let _ = writeln!(out, "{I2}</creationInfo>");

    if include_arrivals {
        for (k, a) in o.arrivals.iter().enumerate() {
            let _ = writeln!(
                out,
                "{I2}<arrival publicID=\"{base}/arrival/{version_label}/{k}\">"
            );
            simple(out, I3, "pickID", format!("{base}/pick/{}", a.pick_index));
            if let Some(ph) = a.phase {
                simple(out, I3, "phase", ph);
            } else if let Some(p) = picks.get(a.pick_index) {
                simple(out, I3, "phase", p.phase);
            }
            if a.azimuth.is_finite() {
                simple(out, I3, "azimuth", fmt_f64(a.azimuth));
            }
            if a.distance_km.is_finite() {
                simple(out, I3, "distance", fmt_f64(a.distance_km / km_deg));
                simple(out, I3, "qn:distanceKm", fmt_f64(a.distance_km));
            }
            quantity(out, I3, "takeoffAngle", a.takeoff, None);
            if a.travel_time.is_finite() {
                simple(out, I3, "qn:travelTimeSec", fmt_f64(a.travel_time));
            }
            if a.residual.is_finite() {
                simple(out, I3, "timeResidual", fmt_f64(a.residual));
            }
            simple(
                out,
                I3,
                "timeWeight",
                fmt_f64(if a.used { a.weight } else { 0.0 }),
            );
            let _ = write!(
                out,
                "{I3}<qn:arrivalMeta pickIndex=\"{}\" nslc=\"{}\" used=\"{}\"",
                a.pick_index,
                esc(&a.nslc.to_string()),
                a.used
            );
            if let Some(ph) = a.phase {
                let _ = write!(out, " explicitPhase=\"{ph}\"");
            }
            attr_opt_f64(out, "weight", a.weight);
            attr_opt_f64(out, "travelTime", a.travel_time);
            let _ = writeln!(out, "/>");
            let _ = writeln!(out, "{I2}</arrival>");
        }
    }
    let _ = writeln!(out, "{I1}</origin>");
}

/// Indents of the elements under `<event>`, one to three levels deep.
const I1: &str = "      ";
const I2: &str = "        ";
const I3: &str = "          ";

/// The publicIDs one event document is built from.
struct DocIds {
    /// `smi:local/quakeneko/<id>`.
    base: String,
    /// `r<revision>`.
    rev_tag: String,
    /// The preferred origin's publicID.
    pref_origin_id: String,
}

/// Writes an [`AutoEvent`] as a detailed, observatory-grade QuakeML 1.2 XML
/// document including full revision history (`初報` / `更正報` / `最終報` /
/// `撤銷報`), deltas between revisions, picks, arrivals, quality metrics, and
/// station magnitudes.
pub fn auto_event_xml(e: &AutoEvent) -> String {
    let id = if e.id.trim().is_empty() {
        "event-0".to_string()
    } else {
        rid(e.id.trim())
    };
    let base = format!("smi:local/quakeneko/{id}");
    let rev_tag = format!("r{}", e.revision);
    let ids = DocIds {
        pref_origin_id: format!("{base}/origin/{rev_tag}"),
        base,
        rev_tag,
    };
    let DocIds {
        base,
        rev_tag,
        pref_origin_id,
    } = &ids;

    let mut out = String::with_capacity(4096);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        out,
        "<q:quakeml xmlns:q=\"{QUAKEML_NS}\" xmlns=\"{BED_NS}\" xmlns:qn=\"{QN_NS}\">"
    );
    let _ = writeln!(
        out,
        "  <eventParameters publicID=\"smi:local/quakeneko/auto/{id}\">"
    );
    let _ = writeln!(out, "    <creationInfo>");
    simple(&mut out, I1, "agencyID", "QuakeNeko");
    simple(
        &mut out,
        I1,
        "author",
        format!("qn-pipeline {}", env!("CARGO_PKG_VERSION")),
    );
    if e.updated_at.is_finite() {
        simple(&mut out, I1, "creationTime", iso_utc(e.updated_at));
    }
    simple(&mut out, I1, "version", rev_tag);
    let _ = writeln!(out, "    </creationInfo>");

    let _ = writeln!(out, "    <event publicID=\"{base}\">");
    write_event_head(&mut out, e, &ids);
    write_monitor(&mut out, e);
    if let Some(cmt) = &e.event.cmt {
        write_cmt(&mut out, cmt);
    }
    if let Some(plane) = e
        .event
        .detection
        .as_ref()
        .and_then(|d| d.plane_wave.as_ref())
    {
        write_plane_wave(&mut out, plane);
    }
    write_revisions(&mut out, &e.revisions);
    for (k, p) in e.event.picks.iter().enumerate() {
        write_pick(&mut out, base, k, p, e.status);
    }

    // Preferred current origin with full arrivals.
    if let Some(o) = &e.event.origin {
        write_origin_xml(
            &mut out,
            o,
            &OriginXmlCtx {
                base,
                origin_id: pref_origin_id,
                picks: &e.event.picks,
                status: e.status,
                version_label: rev_tag,
                reported_at: e.updated_at,
                include_arrivals: true,
            },
        );
    }

    // Standard QuakeML historical origins for earlier revisions so external
    // QuakeML tools also inspect every prior 更正報 solution natively.
    for (idx, rep) in e.revisions.iter().enumerate() {
        if rep.revision == e.revision && idx + 1 == e.revisions.len() {
            continue;
        }
        if let Some(o) = &rep.origin {
            let hist_id = format!("{base}/origin/history/{}-r{}", idx + 1, rep.revision);
            let label = format!("r{}-{}", rep.revision, report_kind_str(rep.kind));
            write_origin_xml(
                &mut out,
                o,
                &OriginXmlCtx {
                    base,
                    origin_id: &hist_id,
                    picks: &e.event.picks,
                    status: rep.status,
                    version_label: &label,
                    reported_at: rep.reported_at,
                    include_arrivals: false,
                },
            );
        }
    }

    write_magnitudes(&mut out, e, &ids);
    write_station_magnitudes(&mut out, e, &ids);

    let _ = writeln!(out, "    </event>");
    let _ = writeln!(out, "  </eventParameters>");
    let _ = writeln!(out, "</q:quakeml>");
    out
}

/// Preferred origin / magnitude ids, event type, certainty and comment.
fn write_event_head(out: &mut String, e: &AutoEvent, ids: &DocIds) {
    let DocIds {
        base,
        rev_tag,
        pref_origin_id,
    } = ids;
    if e.event.origin.is_some() {
        simple(out, I1, "preferredOriginID", pref_origin_id);
    }
    if let Some(m) = crate::magnitude::event_headline(&e.event, &[])
        && let Some(k) = e.event.magnitudes.iter().position(|x| std::ptr::eq(x, m))
    {
        simple(
            out,
            I1,
            "preferredMagnitudeID",
            format!("{base}/magnitude/{rev_tag}/{k}"),
        );
    }
    simple(
        out,
        I1,
        "type",
        if e.status == EventStatus::Withdrawn {
            "not existing"
        } else {
            "earthquake"
        },
    );
    simple(
        out,
        I1,
        "typeCertainty",
        if e.status == EventStatus::Final {
            "known"
        } else {
            "suspected"
        },
    );
    if !e.event.comment.trim().is_empty() {
        let _ = writeln!(
            out,
            "{I1}<comment><text>{}</text></comment>",
            esc(e.event.comment.trim())
        );
    }
}

/// Monitor metadata and local / UTC timestamps (`qn:monitor`).
fn write_monitor(out: &mut String, e: &AutoEvent) {
    let _ = write!(
        out,
        "{I1}<qn:monitor eventId=\"{}\" status=\"{}\" revision=\"{}\" reportCount=\"{}\"",
        esc(&e.id),
        status_str(e.status),
        e.revision,
        e.revisions.len()
    );
    if e.created_at.is_finite() {
        let _ = write!(
            out,
            " createdAt=\"{}\" createdAtEpoch=\"{}\"",
            iso_utc(e.created_at),
            fmt_f64(e.created_at)
        );
    }
    if e.updated_at.is_finite() {
        let _ = write!(
            out,
            " updatedAt=\"{}\" updatedAtEpoch=\"{}\"",
            iso_utc(e.updated_at),
            fmt_f64(e.updated_at)
        );
    }
    let _ = writeln!(out, ">");
    if e.created_at.is_finite() {
        simple(out, I2, "qn:createdAtLocal", iso_local(e.created_at));
    }
    if e.updated_at.is_finite() {
        simple(out, I2, "qn:updatedAtLocal", iso_local(e.updated_at));
    }
    let _ = writeln!(out, "{I1}</qn:monitor>");
}

/// Moment-tensor solution (`qn:cmt`).
fn write_cmt(out: &mut String, cmt: &CmtSolution) {
    let _ = writeln!(
        out,
        "{I1}<qn:cmt mw=\"{:.3}\" m0=\"{:.6e}\" dc=\"{:.4}\" vr=\"{:.4}\" quality=\"{}\" nSta=\"{}\" nComp=\"{}\" lat=\"{:.4}\" lon=\"{:.4}\" depthKm=\"{:.2}\" shiftS=\"{:.2}\" bandLo=\"{}\" bandHi=\"{}\">",
        cmt.mw,
        cmt.m0,
        cmt.dc,
        cmt.vr,
        cmt.quality,
        cmt.n_sta,
        cmt.n_comp,
        cmt.lat,
        cmt.lon,
        cmt.depth_km,
        cmt.shift_s,
        cmt.band_lo,
        cmt.band_hi,
    );
    let _ = writeln!(
        out,
        "{I2}<qn:nodalPlane index=\"1\" strike=\"{:.1}\" dip=\"{:.1}\" rake=\"{:.1}\"/>",
        cmt.plane1.strike, cmt.plane1.dip, cmt.plane1.rake
    );
    let _ = writeln!(
        out,
        "{I2}<qn:nodalPlane index=\"2\" strike=\"{:.1}\" dip=\"{:.1}\" rake=\"{:.1}\"/>",
        cmt.plane2.strike, cmt.plane2.dip, cmt.plane2.rake
    );
    let _ = writeln!(
        out,
        "{I2}<qn:momentTensor nn=\"{:.6e}\" ee=\"{:.6e}\" dd=\"{:.6e}\" ne=\"{:.6e}\" nd=\"{:.6e}\" ed=\"{:.6e}\"/>",
        cmt.mt[0], cmt.mt[1], cmt.mt[2], cmt.mt[3], cmt.mt[4], cmt.mt[5]
    );
    let _ = writeln!(out, "{I1}</qn:cmt>");
}

/// The plane wave through the first P arrivals (`qn:planeWave`), the
/// monitor's teleseismic flag ([`PlaneWave::suspect`]).
fn write_plane_wave(out: &mut String, plane: &PlaneWave) {
    let _ = writeln!(
        out,
        "{I1}<qn:planeWave apparentVelocityKmS=\"{}\" backAzimuthDeg=\"{}\" rmsS=\"{}\" nStations=\"{}\" suspect=\"{}\"/>",
        plane.apparent_velocity_km_s,
        fmt_f64(plane.back_azimuth_deg),
        fmt_f64(plane.rms_s),
        plane.n_stations,
        plane.suspect,
    );
}

/// Complete revision bulletin (`qn:revisions`): 初報 / 更正報 / 最終報 /
/// 撤銷報, each with its origin, magnitudes and delta to the report before.
fn write_revisions(out: &mut String, revisions: &[RevisionRecord]) {
    if revisions.is_empty() {
        return;
    }
    let _ = writeln!(out, "{I1}<qn:revisions count=\"{}\">", revisions.len());
    let mut prev_rep: Option<&RevisionRecord> = None;
    for (idx, rep) in revisions.iter().enumerate() {
        let _ = write!(
            out,
            "{I2}<qn:report index=\"{}\" revision=\"{}\" kind=\"{}\" label=\"{}\" status=\"{}\" nPicks=\"{}\"",
            idx + 1,
            rep.revision,
            report_kind_str(rep.kind),
            report_kind_label(rep.kind),
            status_str(rep.status),
            rep.n_picks
        );
        if rep.reported_at.is_finite() {
            let _ = write!(
                out,
                " reportedAt=\"{}\" reportedAtEpoch=\"{}\" reportedAtLocal=\"{}\"",
                iso_utc(rep.reported_at),
                fmt_f64(rep.reported_at),
                iso_local(rep.reported_at)
            );
        }
        let _ = writeln!(out, ">");
        if let Some(o) = &rep.origin {
            write_report_origin(out, o);
        }
        if !rep.magnitudes.is_empty() {
            write_report_magnitudes(out, &rep.magnitudes);
        }
        // Delta vs previous report for every revision / final report.
        if let (Some(prev), Some(curr_o)) = (prev_rep, &rep.origin)
            && let Some(prev_o) = &prev.origin
        {
            write_report_delta(out, prev, prev_o, rep, curr_o);
        }
        let _ = writeln!(out, "{I2}</qn:report>");
        prev_rep = Some(rep);
    }
    let _ = writeln!(out, "{I1}</qn:revisions>");
}

/// One report's origin summary (`qn:origin`).
fn write_report_origin(out: &mut String, o: &Origin) {
    let h = &o.hypo;
    let _ = write!(out, "{I3}<qn:origin");
    if h.time.is_finite() {
        let _ = write!(
            out,
            " time=\"{}\" timeEpoch=\"{}\" timeLocal=\"{}\"",
            iso_utc(h.time),
            fmt_f64(h.time),
            iso_local(h.time)
        );
    }
    attr_opt_f64(out, "lat", h.lat);
    attr_opt_f64(out, "lon", h.lon);
    attr_opt_f64(out, "depthKm", h.depth_km);
    let _ = write!(
        out,
        " depthFixed=\"{}\" depthSource=\"{}\"",
        o.depth_fixed, o.depth_source
    );
    attr_opt_f64(out, "rms", o.rms);
    attr_opt_f64(out, "erhKm", o.erh_km);
    attr_opt_f64(out, "erzKm", o.erz_km);
    attr_opt_f64(out, "gapDeg", o.gap_deg);
    attr_opt_f64(out, "dminKm", o.dmin_km);
    attr_quality_char(out, "quality", o.quality);
    attr_quality_char(out, "qualityFit", o.quality_fit);
    attr_quality_char(out, "qualityGeometry", o.quality_geometry);
    let _ = write!(
        out,
        " nStations=\"{}\" nP=\"{}\" nS=\"{}\" iterations=\"{}\" converged=\"{}\"",
        o.n_stations, o.n_p, o.n_s, o.iterations, o.converged
    );
    if !o.velocity_model.is_empty() {
        let _ = write!(out, " velocityModel=\"{}\"", esc(&o.velocity_model));
    }
    if !o.method.is_empty() {
        let _ = write!(out, " method=\"{}\"", esc(&o.method));
    }
    let _ = writeln!(out, "/>");
}

/// One report's magnitudes with their station magnitudes (`qn:magnitudes`).
fn write_report_magnitudes(out: &mut String, mags: &[Magnitude]) {
    let _ = writeln!(out, "{I3}<qn:magnitudes>");
    for m in mags {
        let _ = write!(
            out,
            "            <qn:magnitude type=\"{}\" stationCount=\"{}\"",
            mag_type(m.mag_type),
            m.n_used()
        );
        attr_opt_f64(out, "value", m.value);
        attr_opt_f64(out, "uncertainty", m.uncertainty);
        if m.station_magnitudes.is_empty() {
            let _ = writeln!(out, "/>");
        } else {
            let _ = writeln!(out, ">");
            for sm in &m.station_magnitudes {
                let _ = write!(
                    out,
                    "              <qn:stationMag network=\"{}\" station=\"{}\" channel=\"{}\" used=\"{}\"",
                    esc(&sm.station.net),
                    esc(&sm.station.sta),
                    esc(&sm.channel),
                    sm.used
                );
                attr_opt_f64(out, "value", sm.value);
                attr_opt_f64(out, "amplitude", sm.amplitude);
                if let Some(period) = sm.period.filter(|v| v.is_finite()) {
                    let _ = write!(out, " period=\"{period}\"");
                }
                attr_opt_f64(out, "distanceKm", sm.distance_km);
                let _ = writeln!(out, "/>");
            }
            let _ = writeln!(out, "            </qn:magnitude>");
        }
    }
    let _ = writeln!(out, "{I3}</qn:magnitudes>");
}

/// Change of a report against the one before it (`qn:delta`).
fn write_report_delta(
    out: &mut String,
    prev: &RevisionRecord,
    prev_o: &Origin,
    rep: &RevisionRecord,
    curr_o: &Origin,
) {
    let _ = write!(out, "{I3}<qn:delta");
    if curr_o.hypo.time.is_finite() && prev_o.hypo.time.is_finite() {
        let _ = write!(
            out,
            " originTimeSec=\"{:.4}\"",
            curr_o.hypo.time - prev_o.hypo.time
        );
    }
    if curr_o.hypo.lat.is_finite()
        && curr_o.hypo.lon.is_finite()
        && prev_o.hypo.lat.is_finite()
        && prev_o.hypo.lon.is_finite()
    {
        let km = geo::distance_km(
            prev_o.hypo.lat,
            prev_o.hypo.lon,
            curr_o.hypo.lat,
            curr_o.hypo.lon,
        );
        if km.is_finite() {
            let _ = write!(out, " epicenterKm=\"{km:.3}\"");
        }
    }
    if curr_o.hypo.depth_km.is_finite() && prev_o.hypo.depth_km.is_finite() {
        let _ = write!(
            out,
            " depthKm=\"{:.3}\"",
            curr_o.hypo.depth_km - prev_o.hypo.depth_km
        );
    }
    if let (Some((_, m1)), Some((_, m0))) = (
        preferred_mag_value(&rep.magnitudes, curr_o),
        preferred_mag_value(&prev.magnitudes, prev_o),
    ) {
        let _ = write!(out, " magnitude=\"{:.3}\"", m1 - m0);
    }
    if curr_o.rms.is_finite() && prev_o.rms.is_finite() {
        let _ = write!(out, " rms=\"{:.4}\"", curr_o.rms - prev_o.rms);
    }
    let _ = write!(
        out,
        " nStations=\"{}\" nPicks=\"{}\"",
        curr_o.n_stations as isize - prev_o.n_stations as isize,
        rep.n_picks as isize - prev.n_picks as isize
    );
    let _ = writeln!(out, "/>");
}

/// One `<pick>` with its QuakeNeko metadata.
fn write_pick(out: &mut String, base: &str, k: usize, p: &Pick, status: EventStatus) {
    let _ = writeln!(out, "{I1}<pick publicID=\"{base}/pick/{k}\">");
    let unc = (p.uncertainty.is_finite() && p.uncertainty > 0.0).then_some(p.uncertainty);
    let _ = write!(out, "{I2}<time>");
    if p.time.is_finite() {
        let _ = write!(
            out,
            "<value>{}</value><qn:epoch>{}</qn:epoch>",
            iso_utc(p.time),
            fmt_f64(p.time)
        );
    }
    if let Some(u) = unc {
        let _ = write!(out, "<uncertainty>{}</uncertainty>", fmt_f64(u));
    }
    let _ = writeln!(out, "</time>");
    let _ = writeln!(
        out,
        "{I2}<waveformID networkCode=\"{}\" stationCode=\"{}\" locationCode=\"{}\" channelCode=\"{}\"/>",
        esc(&p.nslc.net),
        esc(&p.nslc.sta),
        esc(&p.nslc.loc),
        esc(&p.nslc.cha)
    );
    let onset = match p.onset {
        Onset::Impulsive => "impulsive",
        Onset::Emergent => "emergent",
        Onset::Questionable => "questionable",
    };
    simple(out, I2, "onset", onset);
    simple(out, I2, "phaseHint", p.phase);
    match p.polarity {
        Polarity::Up => simple(out, I2, "polarity", "positive"),
        Polarity::Down => simple(out, I2, "polarity", "negative"),
        Polarity::Unknown => {}
    }
    let (mode, method) = match &p.source {
        PickSource::Manual => ("manual", None),
        PickSource::Ml(m) => ("automatic", Some(rid(m))),
    };
    if let Some(m) = method {
        simple(
            out,
            I2,
            "methodID",
            format!("smi:local/quakeneko/method/{m}"),
        );
    }
    simple(out, I2, "evaluationMode", mode);
    simple(
        out,
        I2,
        "evaluationStatus",
        if status == EventStatus::Final {
            "final"
        } else {
            "preliminary"
        },
    );
    let _ = write!(
        out,
        "{I2}<qn:pickMeta source=\"{}\" weightCode=\"{}\"",
        esc(&source_str(&p.source)),
        p.weight
    );
    if let Some(prob) = p.probability.filter(|v| v.is_finite()) {
        let _ = write!(out, " probability=\"{prob}\"");
    }
    let _ = writeln!(out, "/>");
    let _ = writeln!(out, "{I1}</pick>");
}

/// Magnitudes with their `stationMagnitudeContribution`s.
fn write_magnitudes(out: &mut String, e: &AutoEvent, ids: &DocIds) {
    let DocIds {
        base,
        rev_tag,
        pref_origin_id,
    } = ids;
    for (k, m) in e.event.magnitudes.iter().enumerate() {
        let mag_id = format!("{base}/magnitude/{rev_tag}/{k}");
        let _ = writeln!(out, "{I1}<magnitude publicID=\"{mag_id}\">");
        quantity(out, I2, "mag", m.value, Some(m.uncertainty));
        simple(out, I2, "type", mag_type(m.mag_type));
        if e.event.origin.is_some() {
            simple(out, I2, "originID", pref_origin_id);
        }
        simple(out, I2, "stationCount", m.n_used());
        simple(
            out,
            I2,
            "evaluationMode",
            if e.event.picks.iter().any(|p| p.source == PickSource::Manual) {
                "manual"
            } else {
                "automatic"
            },
        );
        for (j, sm) in m.station_magnitudes.iter().enumerate() {
            if !sm.value.is_finite() {
                continue;
            }
            let _ = writeln!(out, "{I2}<stationMagnitudeContribution>");
            simple(
                out,
                I3,
                "stationMagnitudeID",
                format!("{mag_id}/station/{j}"),
            );
            simple(out, I3, "weight", if sm.used { "1" } else { "0" });
            let _ = writeln!(out, "{I2}</stationMagnitudeContribution>");
        }
        let _ = writeln!(out, "{I1}</magnitude>");
    }
}

/// Every `<stationMagnitude>`, magnitude by magnitude.
fn write_station_magnitudes(out: &mut String, e: &AutoEvent, ids: &DocIds) {
    let DocIds {
        base,
        rev_tag,
        pref_origin_id,
    } = ids;
    for (k, m) in e.event.magnitudes.iter().enumerate() {
        let mag_id = format!("{base}/magnitude/{rev_tag}/{k}");
        for (j, sm) in m.station_magnitudes.iter().enumerate() {
            let _ = writeln!(
                out,
                "{I1}<stationMagnitude publicID=\"{mag_id}/station/{j}\">"
            );
            if e.event.origin.is_some() {
                simple(out, I2, "originID", pref_origin_id);
            }
            quantity(out, I2, "mag", sm.value, None);
            simple(out, I2, "type", mag_type(sm.mag_type));
            let _ = writeln!(
                out,
                "{I2}<waveformID networkCode=\"{}\" stationCode=\"{}\" channelCode=\"{}\"/>",
                esc(&sm.station.net),
                esc(&sm.station.sta),
                esc(&sm.channel)
            );
            let _ = write!(
                out,
                "{I2}<qn:stationMagMeta magIndex=\"{k}\" used=\"{}\"",
                sm.used
            );
            attr_opt_f64(out, "amplitude", sm.amplitude);
            if let Some(period) = sm.period.filter(|v| v.is_finite()) {
                let _ = write!(out, " period=\"{period}\"");
            }
            attr_opt_f64(out, "distanceKm", sm.distance_km);
            let _ = writeln!(out, "/>");
            let _ = writeln!(out, "{I1}</stationMagnitude>");
        }
    }
}

// ------------------------------------------------------------------ parser

fn attr_str(el: &BytesStart<'_>, name: &str) -> Option<String> {
    for attr in el.attributes().flatten() {
        if attr.key.as_ref() == name.as_bytes() {
            return attr.unescape_value().ok().map(|s| s.into_owned());
        }
    }
    None
}

fn attr<T: FromStr>(el: &BytesStart<'_>, name: &str) -> Option<T> {
    attr_str(el, name)?.parse().ok()
}

/// A number, NaN when it is missing or unreadable.
fn attr_f64(el: &BytesStart<'_>, name: &str) -> f64 {
    attr(el, name).unwrap_or(f64::NAN)
}

/// A time: `{name}Epoch` (exact), else the ISO time `name`.
fn attr_time(el: &BytesStart<'_>, name: &str) -> Option<Epoch> {
    attr(el, &format!("{name}Epoch")).or_else(|| attr_str(el, name).and_then(|s| parse_iso_utc(&s)))
}

fn attr_char(el: &BytesStart<'_>, name: &str) -> Option<char> {
    attr_str(el, name).and_then(|s| s.chars().next())
}

fn parse_iso_utc(s: &str) -> Option<Epoch> {
    time::parse(s.trim())
}

fn empty_origin() -> Origin {
    Origin {
        hypo: Hypocenter {
            time: f64::NAN,
            lat: f64::NAN,
            lon: f64::NAN,
            depth_km: f64::NAN,
        },
        rms: f64::NAN,
        erh_km: f64::NAN,
        erz_km: f64::NAN,
        gap_deg: f64::NAN,
        dmin_km: f64::NAN,
        quality: ' ',
        quality_fit: ' ',
        quality_geometry: ' ',
        n_stations: 0,
        n_p: 0,
        n_s: 0,
        iterations: 0,
        converged: false,
        depth_fixed: false,
        depth_source: DepthSource::Free,
        arrivals: Vec::new(),
        velocity_model: String::new(),
        method: String::new(),
    }
}

/// A `<pick>` being read: the pick, and what must be told apart from its
/// defaults.
struct PickBuilder {
    pick: Pick,
    phase: Option<Phase>,
    source: Option<PickSource>,
}

impl PickBuilder {
    fn new() -> Self {
        Self {
            pick: Pick {
                nslc: Nslc::new("", "", "", ""),
                phase: Phase::P,
                time: f64::NAN,
                uncertainty: f64::NAN,
                weight: 0,
                polarity: Polarity::Unknown,
                onset: Onset::Impulsive,
                source: PickSource::Manual,
                probability: None,
                snr: None,
            },
            phase: None,
            source: None,
        }
    }

    /// The text of the element at `at`.
    fn text(&mut self, at: Place<'_>, text: &str) {
        let p = &mut self.pick;
        match at {
            ("pick", "time", "value") => fill(&mut p.time, parse_iso_utc(text)),
            ("pick", "time", "qn:epoch") => set(&mut p.time, text.parse().ok()),
            ("pick", "time", "uncertainty") => set(&mut p.uncertainty, text.parse().ok()),
            (_, "pick", "onset") => {
                p.onset = match text {
                    "emergent" => Onset::Emergent,
                    "questionable" => Onset::Questionable,
                    _ => Onset::Impulsive,
                };
            }
            (_, "pick", "phaseHint") => self.phase = parse_phase(text),
            (_, "pick", "polarity") => {
                p.polarity = match text {
                    "positive" => Polarity::Up,
                    "negative" => Polarity::Down,
                    _ => Polarity::Unknown,
                };
            }
            (_, "pick", "evaluationMode") if self.source.is_none() => {
                self.source = Some(match text {
                    "manual" => PickSource::Manual,
                    _ => PickSource::Ml("auto".into()),
                });
            }
            _ => {}
        }
    }

    fn finish(self) -> Result<Pick> {
        let missing = || PipelineError::Format("pick missing valid phaseHint".into());
        Ok(Pick {
            phase: self.phase.ok_or_else(missing)?,
            source: self.source.unwrap_or(PickSource::Manual),
            ..self.pick
        })
    }
}

struct ArrivalBuilder {
    pick_index: Option<usize>,
    nslc: Option<Nslc>,
    phase: Option<Phase>,
    explicit_phase: Option<Phase>,
    distance_km: f64,
    azimuth: f64,
    takeoff: f64,
    travel_time: f64,
    residual: f64,
    weight: f64,
    used: Option<bool>,
}

impl ArrivalBuilder {
    fn new() -> Self {
        Self {
            pick_index: None,
            nslc: None,
            phase: None,
            explicit_phase: None,
            distance_km: f64::NAN,
            azimuth: f64::NAN,
            takeoff: f64::NAN,
            travel_time: f64::NAN,
            residual: f64::NAN,
            weight: f64::NAN,
            used: None,
        }
    }

    /// The text of the element at `at`.
    fn text(&mut self, at: Place<'_>, text: &str) {
        let num = || text.parse::<f64>().ok();
        match at {
            (_, "arrival", "phase") => self.phase = parse_phase(text),
            (_, "arrival", "azimuth") => set(&mut self.azimuth, num()),
            (_, "arrival", "distance") => {
                fill(&mut self.distance_km, num().map(|v| v * geo::KM_PER_DEG));
            }
            (_, "arrival", "qn:distanceKm") => set(&mut self.distance_km, num()),
            ("arrival", "takeoffAngle", "value") => set(&mut self.takeoff, num()),
            (_, "arrival", "qn:travelTimeSec") => fill(&mut self.travel_time, num()),
            (_, "arrival", "timeResidual") => set(&mut self.residual, num()),
            (_, "arrival", "timeWeight") => fill(&mut self.weight, num()),
            _ => {}
        }
    }

    /// The arrival; without a channel of its own it takes its pick's.
    fn finish(self, picks: &[Pick]) -> Arrival {
        let pick_index = self.pick_index.unwrap_or(0);
        let of_pick = || picks.get(pick_index).map(|p| p.nslc.clone());
        Arrival {
            pick_index,
            nslc: self
                .nslc
                .or_else(of_pick)
                .unwrap_or_else(|| Nslc::new("", "", "", "")),
            phase: self.explicit_phase.or(self.phase),
            distance_km: self.distance_km,
            azimuth: self.azimuth,
            takeoff: self.takeoff,
            travel_time: self.travel_time,
            residual: self.residual,
            weight: if self.weight.is_finite() {
                self.weight
            } else {
                0.0
            },
            used: self.used.unwrap_or(self.weight > 0.0),
        }
    }
}

/// A `<stationMagnitude>` being read, and the magnitude it belongs to.
struct StationMagBuilder {
    mag_index: Option<usize>,
    mag_type: Option<MagType>,
    sm: StationMagnitude,
}

/// Where a closing element stands: its grandparent, its parent, its name.
type Place<'a> = (&'a str, &'a str, &'a str);

/// `to` becomes `v`, when there is one.
fn set<T>(to: &mut T, v: Option<T>) {
    if let Some(v) = v {
        *to = v;
    }
}

/// `to` becomes `v`, when there is one and `to` has no value yet: the exact
/// `qn:` elements win over the standard ones, which are rounded or in other
/// units.
fn fill(to: &mut f64, v: Option<f64>) {
    if !to.is_finite() {
        set(to, v);
    }
}

/// The text of the element at `at`, inside an `<origin>`.
fn origin_text(o: &mut Origin, at: Place<'_>, text: &str) {
    let num = || text.parse::<f64>().ok();
    let count = || text.parse::<usize>().ok();
    let letter = || text.chars().next();
    match at {
        ("origin", "time", "value") => fill(&mut o.hypo.time, parse_iso_utc(text)),
        ("origin", "time", "qn:epoch") => set(&mut o.hypo.time, num()),
        ("origin", "latitude", "value") => set(&mut o.hypo.lat, num()),
        ("origin", "longitude", "value") => set(&mut o.hypo.lon, num()),
        ("origin", "depth", "value") => fill(&mut o.hypo.depth_km, num().map(|v| v / 1000.0)),
        ("origin", "depth", "uncertainty") => fill(&mut o.erz_km, num().map(|v| v / 1000.0)),
        (_, "origin", "qn:depthKm") => set(&mut o.hypo.depth_km, num()),
        (_, "origin", "depthType") => o.depth_fixed = text == "operator assigned",
        (_, "origin", "qn:depthSource") => {
            o.depth_source = DepthSource::from_name(text).unwrap_or_default();
        }
        (_, "origin", "qn:velocityModel") => o.velocity_model = text.to_string(),
        (_, "quality", "usedStationCount") => set(&mut o.n_stations, count()),
        (_, "quality", "standardError") => set(&mut o.rms, num()),
        (_, "quality", "azimuthalGap") => set(&mut o.gap_deg, num()),
        (_, "quality", "minimumDistance") => {
            fill(&mut o.dmin_km, num().map(|v| v * geo::KM_PER_DEG));
        }
        (_, "quality", "qn:dminKm") => set(&mut o.dmin_km, num()),
        (_, "quality", "qn:nP") => set(&mut o.n_p, count()),
        (_, "quality", "qn:nS") => set(&mut o.n_s, count()),
        (_, "quality", "qn:hypo71Quality") => set(&mut o.quality, letter()),
        (_, "quality", "qn:qualityFit") => set(&mut o.quality_fit, letter()),
        (_, "quality", "qn:qualityGeometry") => set(&mut o.quality_geometry, letter()),
        (_, "originUncertainty", "horizontalUncertainty") => {
            fill(&mut o.erh_km, num().map(|v| v / 1000.0));
        }
        (_, "originUncertainty", "qn:erhKm") => set(&mut o.erh_km, num()),
        (_, "originUncertainty", "qn:erzKm") => set(&mut o.erz_km, num()),
        _ => {}
    }
}

/// A `qn:cmt` being read. `mt` is the threshold: only a fully parseable
/// moment tensor lets the finished value become a `CmtSolution`; every
/// other field defaults to `NaN` / `0` / `' '` when missing or unreadable.
struct CmtBuilder {
    lat: f64,
    lon: f64,
    depth_km: f64,
    shift_s: f64,
    mt: Option<[f64; 6]>,
    m0: f64,
    mw: f64,
    dc: f64,
    plane1: qn_core::FocalPlane,
    plane2: qn_core::FocalPlane,
    vr: f64,
    n_sta: usize,
    n_comp: usize,
    band_lo: f64,
    band_hi: f64,
    quality: char,
}

impl CmtBuilder {
    fn new() -> Self {
        Self {
            lat: f64::NAN,
            lon: f64::NAN,
            depth_km: f64::NAN,
            shift_s: f64::NAN,
            mt: None,
            m0: f64::NAN,
            mw: f64::NAN,
            dc: f64::NAN,
            plane1: qn_core::FocalPlane {
                strike: f64::NAN,
                dip: f64::NAN,
                rake: f64::NAN,
            },
            plane2: qn_core::FocalPlane {
                strike: f64::NAN,
                dip: f64::NAN,
                rake: f64::NAN,
            },
            vr: f64::NAN,
            n_sta: 0,
            n_comp: 0,
            band_lo: f64::NAN,
            band_hi: f64::NAN,
            quality: ' ',
        }
    }

    fn finish(self) -> Option<CmtSolution> {
        let mt = self.mt?;
        Some(CmtSolution {
            lat: self.lat,
            lon: self.lon,
            depth_km: self.depth_km,
            shift_s: self.shift_s,
            mt,
            m0: self.m0,
            mw: self.mw,
            dc: self.dc,
            plane1: self.plane1,
            plane2: self.plane2,
            vr: self.vr,
            n_sta: self.n_sta,
            n_comp: self.n_comp,
            gap_deg: f64::NAN,
            band_lo: self.band_lo,
            band_hi: self.band_hi,
            quality: self.quality,
            fits: Vec::new(),
        })
    }
}

/// What [`parse_auto_event_xml`] has read so far.
#[derive(Default)]
struct Parser {
    path: Vec<String>,
    saw_monitor: bool,
    event_id: String,
    status: Option<EventStatus>,
    revision: Option<u32>,
    created_at: Epoch,
    updated_at: Epoch,
    comment: String,
    preferred_origin_id: Option<String>,
    revisions: Vec<RevisionRecord>,
    cur_report: Option<RevisionRecord>,
    picks: Vec<Pick>,
    cur_pick: Option<PickBuilder>,
    origins: Vec<(String, Origin)>,
    cur_origin: Option<(String, Origin)>,
    cur_arrival: Option<ArrivalBuilder>,
    magnitudes: Vec<Magnitude>,
    cur_mag: Option<Magnitude>,
    station_mags: Vec<StationMagBuilder>,
    cur_sm: Option<StationMagBuilder>,
    cmt: Option<CmtSolution>,
    cur_cmt: Option<CmtBuilder>,
    plane_wave: Option<PlaneWave>,
}

impl Parser {
    /// An opening (or empty, `is_empty`) element.
    fn start(&mut self, el: &BytesStart<'_>, is_empty: bool) -> Result<()> {
        let name = String::from_utf8_lossy(el.name().as_ref()).into_owned();
        let in_event = self.path.last().is_some_and(|p| p == "event");
        let num = |k: &str| attr_f64(el, k);
        let text = |k: &str| attr_str(el, k).unwrap_or_default();
        let count = |k: &str| attr::<usize>(el, k).unwrap_or(0);
        let yes = |k: &str| attr::<bool>(el, k).unwrap_or(false);
        let letter = |k: &str| attr_char(el, k).unwrap_or(' ');
        match name.as_str() {
            "qn:planeWave" => {
                self.plane_wave = Some(PlaneWave {
                    apparent_velocity_km_s: num("apparentVelocityKmS"),
                    back_azimuth_deg: num("backAzimuthDeg"),
                    rms_s: num("rmsS"),
                    n_stations: count("nStations"),
                    suspect: yes("suspect"),
                });
            }
            "qn:cmt" => {
                self.cur_cmt = Some(CmtBuilder {
                    lat: num("lat"),
                    lon: num("lon"),
                    depth_km: num("depthKm"),
                    shift_s: num("shiftS"),
                    m0: num("m0"),
                    mw: num("mw"),
                    dc: num("dc"),
                    vr: num("vr"),
                    n_sta: count("nSta"),
                    n_comp: count("nComp"),
                    band_lo: num("bandLo"),
                    band_hi: num("bandHi"),
                    quality: letter("quality"),
                    ..CmtBuilder::new()
                });
            }
            "qn:nodalPlane" => {
                if let Some(c) = &mut self.cur_cmt {
                    let target = match attr::<usize>(el, "index") {
                        Some(1) => &mut c.plane1,
                        Some(2) => &mut c.plane2,
                        _ => return Ok(()),
                    };
                    target.strike = attr_f64(el, "strike");
                    target.dip = attr_f64(el, "dip");
                    target.rake = attr_f64(el, "rake");
                }
            }
            "qn:momentTensor" => {
                if let Some(c) = &mut self.cur_cmt {
                    let vals = [
                        attr::<f64>(el, "nn"),
                        attr::<f64>(el, "ee"),
                        attr::<f64>(el, "dd"),
                        attr::<f64>(el, "ne"),
                        attr::<f64>(el, "nd"),
                        attr::<f64>(el, "ed"),
                    ];
                    if vals.iter().all(|v| v.is_some_and(|x| x.is_finite())) {
                        c.mt = Some([
                            vals[0].unwrap(),
                            vals[1].unwrap(),
                            vals[2].unwrap(),
                            vals[3].unwrap(),
                            vals[4].unwrap(),
                            vals[5].unwrap(),
                        ]);
                    }
                }
            }
            "qn:monitor" => {
                self.saw_monitor = true;
                set(&mut self.event_id, attr_str(el, "eventId"));
                self.status = parse_status(&text("status"));
                self.revision = attr(el, "revision");
                set(&mut self.created_at, attr_time(el, "createdAt"));
                set(&mut self.updated_at, attr_time(el, "updatedAt"));
            }
            "qn:report" => {
                let missing = |what: &str| {
                    PipelineError::Format(format!("qn:report missing {what} attribute"))
                };
                self.cur_report = Some(RevisionRecord {
                    revision: attr(el, "revision").ok_or_else(|| missing("revision"))?,
                    status: parse_status(&text("status")).ok_or_else(|| missing("valid status"))?,
                    kind: parse_report_kind(&text("kind")).ok_or_else(|| missing("valid kind"))?,
                    reported_at: attr_time(el, "reportedAt").unwrap_or(f64::NAN),
                    origin: None,
                    magnitudes: Vec::new(),
                    n_picks: count("nPicks"),
                });
            }
            "qn:origin" => {
                if let Some(rep) = &mut self.cur_report {
                    rep.origin = Some(Origin {
                        hypo: Hypocenter {
                            time: attr_time(el, "time").unwrap_or(f64::NAN),
                            lat: num("lat"),
                            lon: num("lon"),
                            depth_km: num("depthKm"),
                        },
                        depth_fixed: yes("depthFixed"),
                        depth_source: DepthSource::from_name(&text("depthSource"))
                            .unwrap_or_default(),
                        rms: num("rms"),
                        erh_km: num("erhKm"),
                        erz_km: num("erzKm"),
                        gap_deg: num("gapDeg"),
                        dmin_km: num("dminKm"),
                        quality: letter("quality"),
                        quality_fit: letter("qualityFit"),
                        quality_geometry: letter("qualityGeometry"),
                        n_stations: count("nStations"),
                        n_p: count("nP"),
                        n_s: count("nS"),
                        iterations: count("iterations"),
                        converged: yes("converged"),
                        velocity_model: text("velocityModel"),
                        method: text("method"),
                        arrivals: Vec::new(),
                    });
                }
            }
            "qn:solver" => {
                if let Some((_, o)) = &mut self.cur_origin {
                    set(&mut o.converged, attr(el, "converged"));
                    set(&mut o.iterations, attr(el, "iterations"));
                    set(&mut o.method, attr_str(el, "method"));
                }
            }
            "qn:magnitude" => {
                if let Some(rep) = &mut self.cur_report
                    && let Some(mag_type) = parse_mag_type(&text("type"))
                {
                    rep.magnitudes.push(Magnitude {
                        mag_type,
                        value: num("value"),
                        uncertainty: num("uncertainty"),
                        station_magnitudes: Vec::new(),
                    });
                }
            }
            "qn:stationMag" => {
                if let Some(rep) = &mut self.cur_report
                    && let Some(m) = rep.magnitudes.last_mut()
                {
                    m.station_magnitudes.push(StationMagnitude {
                        station: StationId::new(&text("network"), &text("station")),
                        channel: text("channel"),
                        mag_type: m.mag_type,
                        value: num("value"),
                        amplitude: num("amplitude"),
                        period: attr(el, "period"),
                        distance_km: num("distanceKm"),
                        used: attr(el, "used").unwrap_or(true),
                    });
                }
            }
            "pick" if in_event => self.cur_pick = Some(PickBuilder::new()),
            "waveformID" => {
                let (net, sta) = (text("networkCode"), text("stationCode"));
                let cha = text("channelCode");
                if let Some(p) = &mut self.cur_pick {
                    p.pick.nslc = Nslc::new(&net, &sta, &text("locationCode"), &cha);
                } else if let Some(b) = &mut self.cur_sm {
                    b.sm.station = StationId::new(&net, &sta);
                    b.sm.channel = cha;
                }
            }
            "qn:pickMeta" => {
                if let Some(p) = &mut self.cur_pick {
                    if let Some(s) = attr_str(el, "source") {
                        p.source = Some(parse_source(&s));
                    }
                    if let Some(w) = attr::<u32>(el, "weightCode") {
                        p.pick.weight = w as u8;
                    }
                    p.pick.probability = attr::<f64>(el, "probability").map(|v| v as f32);
                }
            }
            "origin" if in_event => self.cur_origin = Some((text("publicID"), empty_origin())),
            "arrival" if self.path.last().is_some_and(|p| p == "origin") => {
                self.cur_arrival = Some(ArrivalBuilder::new());
            }
            "qn:arrivalMeta" => {
                if let Some(a) = &mut self.cur_arrival {
                    a.pick_index = attr(el, "pickIndex");
                    a.nslc = Nslc::parse(&text("nslc")).or(a.nslc.take());
                    a.used = attr(el, "used");
                    set(&mut a.weight, attr(el, "weight"));
                    set(&mut a.travel_time, attr(el, "travelTime"));
                    a.explicit_phase = parse_phase(&text("explicitPhase")).or(a.explicit_phase);
                }
            }
            "magnitude" if in_event => {
                self.cur_mag = Some(Magnitude {
                    mag_type: MagType::ML,
                    value: f64::NAN,
                    uncertainty: f64::NAN,
                    station_magnitudes: Vec::new(),
                });
            }
            "stationMagnitude" if in_event => {
                self.cur_sm = Some(StationMagBuilder {
                    mag_index: None,
                    mag_type: None,
                    sm: StationMagnitude {
                        station: StationId::new("", ""),
                        channel: String::new(),
                        mag_type: MagType::ML,
                        value: f64::NAN,
                        amplitude: f64::NAN,
                        period: None,
                        distance_km: f64::NAN,
                        used: true,
                    },
                });
            }
            "qn:stationMagMeta" => {
                if let Some(b) = &mut self.cur_sm {
                    b.mag_index = attr(el, "magIndex");
                    set(&mut b.sm.used, attr(el, "used"));
                    set(&mut b.sm.amplitude, attr(el, "amplitude"));
                    b.sm.period = attr(el, "period");
                    set(&mut b.sm.distance_km, attr(el, "distanceKm"));
                }
            }
            _ => {}
        }
        if !is_empty {
            self.path.push(name);
        }
        Ok(())
    }

    /// A closing element `name`, with the text read since the last opening one.
    fn end(&mut self, name: &str, text: &str) -> Result<()> {
        if self.path.pop().as_deref() != Some(name) {
            return Err(PipelineError::Format(format!(
                "mismatched closing tag </{name}>"
            )));
        }
        let above = |k: usize| self.path.iter().rev().nth(k).map_or("", String::as_str);
        let at = (above(1), above(0), name);
        let text = text.trim();
        if let Some(p) = &mut self.cur_pick {
            p.text(at, text);
        }
        if let Some((_, o)) = &mut self.cur_origin {
            origin_text(o, at, text);
        }
        if let Some(a) = &mut self.cur_arrival {
            a.text(at, text);
        }
        if let Some(m) = &mut self.cur_mag {
            match at {
                ("magnitude", "mag", "value") => set(&mut m.value, text.parse().ok()),
                ("magnitude", "mag", "uncertainty") => {
                    set(&mut m.uncertainty, text.parse().ok());
                }
                (_, "magnitude", "type") => set(&mut m.mag_type, parse_mag_type(text)),
                _ => {}
            }
        }
        if let Some(b) = &mut self.cur_sm {
            match at {
                ("stationMagnitude", "mag", "value") => set(&mut b.sm.value, text.parse().ok()),
                (_, "stationMagnitude", "type") => {
                    b.mag_type = parse_mag_type(text).or(b.mag_type);
                }
                _ => {}
            }
        }
        match at {
            (_, "event", "preferredOriginID") if !text.is_empty() => {
                self.preferred_origin_id = Some(text.to_string());
            }
            ("event", "comment", "text") => self.comment = text.to_string(),
            (_, _, "qn:report") => self.revisions.extend(self.cur_report.take()),
            (_, "event", "pick") => {
                if let Some(p) = self.cur_pick.take() {
                    self.picks.push(p.finish()?);
                }
            }
            (_, "origin", "arrival") => {
                if let Some(a) = self.cur_arrival.take()
                    && let Some((_, o)) = &mut self.cur_origin
                {
                    o.arrivals.push(a.finish(&self.picks));
                }
            }
            (_, "event", "origin") => self.origins.extend(self.cur_origin.take()),
            (_, "event", "magnitude") => self.magnitudes.extend(self.cur_mag.take()),
            (_, "event", "stationMagnitude") => self.station_mags.extend(self.cur_sm.take()),
            (_, "event", "qn:cmt") => {
                if let Some(c) = self.cur_cmt.take() {
                    if let Some(cmt) = c.finish() {
                        self.cmt = Some(cmt);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The event, once the whole document is read.
    fn finish(self) -> Result<AutoEvent> {
        let Parser {
            mut origins,
            mut magnitudes,
            ..
        } = self;
        let fail = |what: &str| PipelineError::Format(what.into());
        if let Some(open) = self.path.last() {
            return Err(fail(&format!("unclosed XML element <{open}>")));
        }
        if !self.saw_monitor {
            return Err(fail("no qn:monitor element: not an automatic event XML"));
        }
        let status = self
            .status
            .ok_or_else(|| fail("qn:monitor missing valid status attribute"))?;
        let revision = self
            .revision
            .ok_or_else(|| fail("qn:monitor missing valid revision attribute"))?;
        if self.event_id.is_empty() {
            return Err(fail("qn:monitor missing eventId attribute"));
        }

        // Attach station magnitudes back onto their parent Magnitude.
        for b in self.station_mags {
            let Some(mag_type) = b.mag_type else {
                continue;
            };
            let parent = b
                .mag_index
                .filter(|&k| k < magnitudes.len())
                .or_else(|| magnitudes.iter().position(|m| m.mag_type == mag_type));
            if let Some(k) = parent {
                magnitudes[k]
                    .station_magnitudes
                    .push(StationMagnitude { mag_type, ..b.sm });
            }
        }

        // The preferred origin, else the first.
        let preferred = self
            .preferred_origin_id
            .and_then(|id| origins.iter().position(|(oid, _)| *oid == id))
            .unwrap_or(0);
        let origin = (preferred < origins.len()).then(|| origins.swap_remove(preferred).1);

        Ok(AutoEvent {
            id: self.event_id.clone(),
            status,
            revision,
            created_at: self.created_at,
            updated_at: self.updated_at,
            event: Event {
                id: self.event_id,
                picks: self.picks,
                origin,
                magnitudes,
                cmt: self.cmt,
                wphase: None,
                comment: self.comment,
                // Only the plane wave of the verdict is written.
                detection: self.plane_wave.map(|plane| Detection {
                    llr: f64::NAN,
                    plane_wave: Some(plane),
                    ..Detection::default()
                }),
            },
            revisions: self.revisions,
        })
    }
}

/// Reads an automatic event XML file written by [`auto_event_xml`].
pub fn parse_auto_event_xml(text: &str) -> Result<AutoEvent> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(false);

    let mut text_buf = String::new();
    let mut parser = Parser {
        created_at: f64::NAN,
        updated_at: f64::NAN,
        ..Parser::default()
    };

    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(XmlEvent::Start(ref el)) => {
                text_buf.clear();
                parser.start(el, false)?;
            }
            Ok(XmlEvent::Empty(ref el)) => parser.start(el, true)?,
            Ok(XmlEvent::Text(e)) => {
                let s = e
                    .decode()
                    .map_err(|err| PipelineError::Format(format!("invalid XML text: {err}")))?;
                text_buf.push_str(&s);
            }
            Ok(XmlEvent::CData(e)) => {
                let s = e
                    .decode()
                    .map_err(|err| PipelineError::Format(format!("invalid XML CDATA: {err}")))?;
                text_buf.push_str(&s);
            }
            Ok(XmlEvent::GeneralRef(e)) => {
                if let Some(ch) = e
                    .resolve_char_ref()
                    .map_err(|err| PipelineError::Format(format!("invalid XML char ref: {err}")))?
                {
                    text_buf.push(ch);
                } else {
                    let name = e.decode().map_err(|err| {
                        PipelineError::Format(format!("invalid XML entity: {err}"))
                    })?;
                    let resolved =
                        quick_xml::escape::resolve_xml_entity(&name).ok_or_else(|| {
                            PipelineError::Format(format!("unknown XML entity &{name};"))
                        })?;
                    text_buf.push_str(resolved);
                }
            }
            Ok(XmlEvent::End(ref el)) => {
                let name = String::from_utf8_lossy(el.name().as_ref()).into_owned();
                parser.end(&name, &text_buf)?;
                text_buf.clear();
            }
            Ok(XmlEvent::Eof) => break,
            Err(err) => {
                return Err(PipelineError::Format(format!("XML parse error: {err}")));
            }
            _ => {}
        }
    }
    parser.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_event() -> AutoEvent {
        let t0 = 1_790_000_000.123_456_7;
        let p1 = Pick {
            nslc: Nslc::new("TW", "YULB", "", "BHZ"),
            phase: Phase::P,
            time: t0 + 4.125,
            uncertainty: 0.05,
            weight: 0,
            polarity: Polarity::Unknown,
            onset: Onset::Impulsive,
            source: PickSource::Ml("auto".into()),
            probability: Some(0.92),
            snr: None,
        };
        let p2 = Pick {
            nslc: Nslc::new("TW", "YULB", "", "BHN"),
            phase: Phase::S,
            time: t0 + 7.45,
            uncertainty: f64::NAN,
            weight: 1,
            polarity: Polarity::Up,
            onset: Onset::Emergent,
            source: PickSource::Ml("auto".into()),
            probability: Some(0.84),
            snr: None,
        };

        let orig1 = Origin {
            hypo: Hypocenter {
                time: t0 - 0.35,
                lat: 23.70,
                lon: 121.75,
                depth_km: 12.0,
            },
            rms: 0.31,
            erh_km: 2.4,
            erz_km: 3.1,
            gap_deg: 165.0,
            dmin_km: 18.0,
            quality: 'C',
            quality_fit: 'B',
            quality_geometry: 'C',
            n_stations: 4,
            n_p: 4,
            n_s: 2,
            iterations: 8,
            converged: true,
            velocity_model: "TW-PS-H14".into(),
            method: "HYPO71/Geiger".into(),
            depth_fixed: true,
            depth_source: DepthSource::Conventional,
            arrivals: Vec::new(),
        };
        let orig2 = Origin {
            hypo: Hypocenter {
                time: t0,
                lat: 23.743_412_345,
                lon: 121.807_8,
                depth_km: 16.9,
            },
            rms: 0.19,
            erh_km: 0.7,
            erz_km: 0.9,
            gap_deg: 132.0,
            dmin_km: 14.5,
            quality: 'B',
            quality_fit: 'A',
            quality_geometry: 'B',
            n_stations: 6,
            n_p: 6,
            n_s: 5,
            iterations: 6,
            converged: true,
            velocity_model: "TW-PS-H14".into(),
            method: "HYPO71/Geiger".into(),
            depth_fixed: false,
            depth_source: DepthSource::Free,
            arrivals: vec![
                Arrival {
                    pick_index: 0,
                    nslc: Nslc::new("TW", "YULB", "", "BHZ"),
                    phase: Some(Phase::P),
                    distance_km: 24.3,
                    azimuth: 215.4,
                    takeoff: 122.0,
                    travel_time: 4.165,
                    residual: -0.04,
                    weight: 1.0,
                    used: true,
                },
                Arrival {
                    pick_index: 1,
                    nslc: Nslc::new("TW", "YULB", "", "BHN"),
                    phase: Some(Phase::S),
                    distance_km: 24.3,
                    azimuth: 215.4,
                    takeoff: 122.0,
                    travel_time: 7.37,
                    residual: 0.08,
                    weight: 0.75,
                    used: true,
                },
            ],
        };
        let mag1 = Magnitude {
            mag_type: MagType::ML,
            value: 4.1,
            uncertainty: 0.25,
            station_magnitudes: Vec::new(),
        };
        let mag2 = Magnitude {
            mag_type: MagType::ML,
            value: 4.35,
            uncertainty: 0.14,
            station_magnitudes: vec![StationMagnitude {
                station: StationId::new("TW", "YULB"),
                channel: "BH?".into(),
                mag_type: MagType::ML,
                value: 4.35,
                amplitude: 128.4,
                period: Some(0.6),
                distance_km: 24.3,
                used: true,
            }],
        };

        AutoEvent {
            id: "20260928182045.10".into(),
            status: EventStatus::Final,
            revision: 2,
            created_at: t0 + 25.0,
            updated_at: t0 + 95.0,
            event: Event {
                id: "20260928182045.10".into(),
                picks: vec![p1, p2],
                origin: Some(orig2.clone()),
                magnitudes: vec![mag2.clone()],
                cmt: None,
                wphase: None,
                comment: "auto monitor & <test>".into(),
                detection: None,
            },
            revisions: vec![
                RevisionRecord {
                    revision: 1,
                    status: EventStatus::Open,
                    kind: ReportKind::Initial,
                    reported_at: t0 + 25.0,
                    origin: Some(orig1),
                    magnitudes: vec![mag1],
                    n_picks: 6,
                },
                RevisionRecord {
                    revision: 2,
                    status: EventStatus::Open,
                    kind: ReportKind::Update,
                    reported_at: t0 + 60.0,
                    origin: Some(orig2.clone()),
                    magnitudes: vec![mag2.clone()],
                    n_picks: 11,
                },
                RevisionRecord {
                    revision: 2,
                    status: EventStatus::Final,
                    kind: ReportKind::Final,
                    reported_at: t0 + 95.0,
                    origin: Some(orig2),
                    magnitudes: vec![mag2],
                    n_picks: 11,
                },
            ],
        }
    }

    #[test]
    fn magnitude_type_names_parse() {
        for t in [
            MagType::ML,
            MagType::MlStar,
            MagType::Md,
            MagType::Mw,
            MagType::MwStar,
            MagType::Mpd,
            MagType::Mj,
            MagType::Mb,
            MagType::MbBb,
            MagType::Ms20,
            MagType::MsBb,
            MagType::Mwp,
            MagType::Mwpd,
            MagType::Mww,
        ] {
            assert_eq!(parse_mag_type(&t.to_string()), Some(t));
        }
        assert_eq!(parse_mag_type(" Ms_BB "), Some(MagType::MsBb));
        assert_eq!(parse_mag_type("MB"), None);
        assert_eq!(parse_mag_type("Ms"), None);
    }

    /// The monitor's file names the headline as `preferredMagnitudeID`
    /// (an Mwp of 6.5 or more from four stations heads the Mj) and the
    /// revision delta compares headlines.
    #[test]
    fn auto_event_xml_prefers_the_headline_magnitude() {
        let counted = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: (0..n)
                .map(|i| StationMagnitude {
                    station: StationId::new("IU", &format!("S{i}")),
                    channel: "BHZ".into(),
                    mag_type,
                    value,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 5_000.0,
                    used: true,
                })
                .collect(),
        };
        let mut a = sample_event();
        let large = vec![
            counted(MagType::Mj, 7.51, 20),
            counted(MagType::Mwp, 7.15, 30),
        ];
        a.event.magnitudes = large.clone();
        let n = a.revisions.len();
        a.revisions[n - 2].magnitudes = vec![counted(MagType::Mj, 7.4, 20)];
        a.revisions[n - 1].magnitudes = large;
        let xml = auto_event_xml(&a);
        let pref = xml
            .lines()
            .find(|l| l.contains("<preferredMagnitudeID>"))
            .expect("a preferred magnitude");
        assert!(pref.ends_with("/1</preferredMagnitudeID>"), "{pref}");
        assert!(xml.contains("magnitude=\"-0.250\""), "{xml}");
    }

    #[test]
    fn quakeml_auto_event_with_revisions_round_trips_losslessly() {
        let a = sample_event();
        let xml = auto_event_xml(&a);
        // Contains standard QuakeML 1.2 + revision bulletin labels + deltas.
        assert!(xml.contains("xmlns=\"http://quakeml.org/xmlns/bed/1.2\""));
        assert!(xml.contains("label=\"初報\""));
        assert!(xml.contains("label=\"更正報\""));
        assert!(xml.contains("label=\"最終報\""));
        assert!(xml.contains("<qn:delta "));
        assert!(xml.contains("<stationMagnitudeContribution>"));
        assert!(xml.contains("origin/history/1-r1"));

        let b = parse_auto_event_xml(&xml).expect("XML parses back");
        assert_eq!(b.id, a.id);
        assert_eq!(b.status, a.status);
        assert_eq!(b.revision, a.revision);
        assert_eq!(b.created_at, a.created_at);
        assert_eq!(b.updated_at, a.updated_at);
        assert_eq!(b.event.comment, a.event.comment);
        assert_eq!(b.revisions.len(), 3);
        assert_eq!(b.revisions[0].kind, ReportKind::Initial);
        assert_eq!(b.revisions[1].kind, ReportKind::Update);
        assert_eq!(b.revisions[2].kind, ReportKind::Final);
        assert_eq!(b.event.picks.len(), 2);
        assert!(b.event.picks[1].uncertainty.is_nan());
        assert_eq!(b.event.picks[1].polarity, Polarity::Up);
        let bo = b.event.origin.as_ref().unwrap();
        let ao = a.event.origin.as_ref().unwrap();
        assert_eq!(bo.hypo, ao.hypo);
        assert_eq!(bo.rms, ao.rms);
        assert_eq!(bo.erh_km, ao.erh_km);
        assert_eq!(bo.erz_km, ao.erz_km);
        assert_eq!(bo.quality, ao.quality);
        assert_eq!(bo.iterations, ao.iterations);
        assert_eq!(bo.converged, ao.converged);
        assert_eq!(bo.method, ao.method);
        assert_eq!(bo.arrivals.len(), 2);
        assert_eq!(bo.arrivals[0].travel_time, ao.arrivals[0].travel_time);
        assert_eq!(bo.arrivals[1].travel_time, ao.arrivals[1].travel_time);
        assert_eq!(b.event.magnitudes.len(), 1);
        assert_eq!(b.event.magnitudes[0].station_magnitudes.len(), 1);
        assert_eq!(b.event.magnitudes[0].station_magnitudes[0].amplitude, 128.4);
        // Idempotent serialization.
        assert_eq!(auto_event_xml(&b), xml);
    }

    fn fnv(text: &str) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in text.bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    /// Variants of [`sample_event`] for the pins: withdrawn with a verdict,
    /// SNRs, a pick by another model, a CMT-less magnitude list with NaN and
    /// an origin of NaN errors, an open one without origin, magnitudes or
    /// revisions, and one with a moment tensor.
    fn pin_events() -> Vec<AutoEvent> {
        let a = sample_event();
        let mut b = a.clone();
        b.status = EventStatus::Withdrawn;
        b.event.detection = Some(qn_core::Detection {
            llr: 12.345_678_9,
            magnitude: Some(3.21),
            silent: vec![qn_core::SilentStation {
                station: "TW.ECB".into(),
                pdet: 0.875,
            }],
            plane_wave: None,
        });
        b.event.picks[0].snr = Some(7.25);
        b.event.picks[1].source = PickSource::Ml("EQTransformer".into());
        b.event.picks[1].polarity = Polarity::Down;
        if let Some(o) = b.event.origin.as_mut() {
            o.erh_km = f64::NAN;
            o.depth_fixed = true;
            o.depth_source = DepthSource::SeismicityPrior;
            o.quality = ' ';
        }
        b.event.magnitudes.push(Magnitude {
            mag_type: MagType::Mpd,
            value: f64::NAN,
            uncertainty: f64::NAN,
            station_magnitudes: Vec::new(),
        });
        let mut c = a.clone();
        c.status = EventStatus::Open;
        c.revision = 0;
        c.event.origin = None;
        c.event.magnitudes.clear();
        c.event.comment = String::new();
        c.revisions.clear();
        let mut d = a.clone();
        d.event.cmt = Some(qn_core::CmtSolution {
            lat: 23.812_345,
            lon: 121.456_789,
            depth_km: 12.345,
            shift_s: -0.375,
            mt: [1.25e15, -2.5e14, -1.0e15, 3.75e14, -6.0e13, 4.5e14],
            m0: 1.618_033_988e15,
            mw: 4.072_5,
            dc: 0.876_54,
            plane1: qn_core::FocalPlane {
                strike: 23.45,
                dip: 67.89,
                rake: -91.25,
            },
            plane2: qn_core::FocalPlane {
                strike: 205.55,
                dip: 22.15,
                rake: -87.05,
            },
            vr: 0.712_34,
            n_sta: 7,
            n_comp: 19,
            gap_deg: 88.0,
            band_lo: 0.02,
            band_hi: 0.05,
            quality: 'B',
            fits: Vec::new(),
        });
        vec![a, b, c, d]
    }

    /// The plane wave of the verdict is written (`qn:planeWave`) and read
    /// back, an infinite apparent velocity included; the rest of the
    /// verdict is not written, and an event without a plane wave writes
    /// none.
    #[test]
    fn plane_wave_round_trips() {
        let mut a = sample_event();
        assert!(!auto_event_xml(&a).contains("qn:planeWave"));
        for (vapp, suspect) in [(12.345_678, true), (f64::INFINITY, false)] {
            let plane = PlaneWave {
                apparent_velocity_km_s: vapp,
                back_azimuth_deg: 41.25,
                rms_s: 0.0625,
                n_stations: 5,
                suspect,
            };
            a.event.detection = Some(Detection {
                llr: 13.5,
                plane_wave: Some(plane.clone()),
                ..Detection::default()
            });
            let xml = auto_event_xml(&a);
            assert!(xml.contains("<qn:planeWave "), "{xml}");
            let d = parse_auto_event_xml(&xml).unwrap().event.detection.unwrap();
            assert_eq!(d.plane_wave, Some(plane));
            assert!(d.llr.is_nan() && d.magnitude.is_none() && d.silent.is_empty());
        }
    }

    /// CMT round-trip: the writer degrades `mw` to 3 decimals, the moment
    /// tensor to 6 significant digits and the nodal planes to 0.1°, and
    /// the reader restores exactly those degraded values. `gap_deg` and
    /// `fits` are never written, so they come back as `NaN` and empty,
    /// and `wphase` stays `None`.
    #[test]
    fn cmt_round_trips_at_written_precision() {
        let mut a = sample_event();
        a.event.cmt = Some(qn_core::CmtSolution {
            lat: 23.812_345,
            lon: 121.456_789,
            depth_km: 12.345,
            shift_s: -0.375,
            mt: [1.25e15, -2.5e14, -1.0e15, 3.75e14, -6.0e13, 4.5e14],
            m0: 1.618_033_988e15,
            mw: 4.072_5,
            dc: 0.876_54,
            plane1: qn_core::FocalPlane {
                strike: 23.45,
                dip: 67.89,
                rake: -91.25,
            },
            plane2: qn_core::FocalPlane {
                strike: 205.55,
                dip: 22.15,
                rake: -87.05,
            },
            vr: 0.712_34,
            n_sta: 7,
            n_comp: 19,
            gap_deg: 88.0,
            band_lo: 0.02,
            band_hi: 0.05,
            quality: 'B',
            fits: Vec::new(),
        });
        let xml = auto_event_xml(&a);
        assert!(xml.contains("<qn:cmt "), "{xml}");
        assert!(xml.contains("<qn:momentTensor "), "{xml}");
        let b = parse_auto_event_xml(&xml).expect("XML parses back");
        assert!(b.event.wphase.is_none());
        let c = b.event.cmt.as_ref().expect("cmt restored");
        // Degraded restores: exactly what the writer's formatting emits.
        assert_eq!(
            c.mw,
            format!("{:.3}", a.event.cmt.as_ref().unwrap().mw)
                .parse::<f64>()
                .unwrap()
        );
        for i in 0..6 {
            assert_eq!(
                c.mt[i],
                format!("{:.6e}", a.event.cmt.as_ref().unwrap().mt[i])
                    .parse::<f64>()
                    .unwrap()
            );
        }
        for (got, want) in [
            (&c.plane1, &a.event.cmt.as_ref().unwrap().plane1),
            (&c.plane2, &a.event.cmt.as_ref().unwrap().plane2),
        ] {
            assert_eq!(
                got.strike,
                format!("{:.1}", want.strike).parse::<f64>().unwrap()
            );
            assert_eq!(got.dip, format!("{:.1}", want.dip).parse::<f64>().unwrap());
            assert_eq!(
                got.rake,
                format!("{:.1}", want.rake).parse::<f64>().unwrap()
            );
        }
        assert!(c.gap_deg.is_nan());
        assert!(c.fits.is_empty());
        // The moment tensor is the threshold: corrupting one component
        // discards the whole solution.
        let bad = xml.replacen(
            &format!("{:.6e}", a.event.cmt.as_ref().unwrap().mt[0]),
            "garbage",
            1,
        );
        assert_ne!(bad, xml);
        let d = parse_auto_event_xml(&bad).expect("document still parses");
        assert!(d.event.cmt.is_none());
        assert!(d.event.wphase.is_none());
    }

    /// The writer's output and the reader's result, to the byte and to the
    /// bit (`Debug` prints every `f64` exactly), as of 2026-12-15.
    /// 2026-12-19: the sample picks carry the neutral picker name `auto`;
    /// with the old `PhaseNet` in its place the hashes are the ones before
    /// (0x6a6c_bff2…, 0xd16b_9315…, 0x2438_0be8…, 0x1902_0c7a… for the XML).
    /// Then events carry the W-phase tensor (`Event::wphase`): the XML is
    /// the same, the result's text gains `wphase: None` (before:
    /// 0xc268_0fd9…, 0x09d5_a218…, 0xc198_8ce8…, 0xc268_0fd9…).
    /// 2026-12-22: origins carry their depth source (`qn:depthSource`, and
    /// `depthSource` on a report's `qn:origin`; the result's text gains
    /// `depth_source`), the sample's held depth from the default-depth grid
    /// (before: 0x02f7_8047…, 0xca48_7eda…, 0xd314_c691… (unchanged, no
    /// origin), 0x6a76_7287… for the XML).
    /// 2026-12-27: `qn:cmt` is read back at written precision (the fourth
    /// event's result gains a degraded `cmt`).
    #[test]
    fn writer_and_reader_are_pinned() {
        let mut got = Vec::new();
        for e in pin_events() {
            let xml = auto_event_xml(&e);
            let back = parse_auto_event_xml(&xml).expect("parses");
            got.push((fnv(&xml), fnv(&format!("{back:?}"))));
        }
        let hex: Vec<String> = got
            .iter()
            .map(|(a, b)| format!("({a:#018x}, {b:#018x})"))
            .collect();
        assert_eq!(
            got,
            [
                (0x3fe9_641d_b99a_788e, 0xfd00_4caf_a22e_473e),
                (0xb640_6a3e_43e6_610d, 0xa3fc_08a9_06e6_1865),
                (0xd314_c691_1c73_5101, 0xa46c_6f1b_59af_a50a),
                (0xdcab_71be_ce1b_0d45, 0xfddd_241b_f4a3_790d),
            ],
            "{}",
            hex.join(", ")
        );
    }

    #[test]
    fn refuses_non_monitor_or_broken_xml() {
        assert!(parse_auto_event_xml("<q:quakeml></q:quakeml>").is_err());
        assert!(parse_auto_event_xml("<q:quakeml><unclosed>").is_err());
        let bad = auto_event_xml(&sample_event()).replace("status=\"final\"", "status=\"weird\"");
        assert!(parse_auto_event_xml(&bad).is_err());
    }

    /// Every way the reader refuses a document, to the message, as of
    /// 2026-12-15.
    #[test]
    fn parser_errors_are_pinned() {
        let good = auto_event_xml(&sample_event());
        let edit = |from: &str, to: &str| {
            assert!(good.contains(from), "{from}");
            good.replacen(from, to, 1)
        };
        let docs = [
            "<q:quakeml></q:quakeml>".to_owned(),
            "<q:quakeml><unclosed>".to_owned(),
            "<q:quakeml><a></b></q:quakeml>".to_owned(),
            "<q:quakeml><a>&nope;</a></q:quakeml>".to_owned(),
            "<q:quakeml><a>&#xD800;</a></q:quakeml>".to_owned(),
            edit("status=\"final\"", "status=\"weird\""),
            edit(" revision=\"2\" reportCount", " reportCount"),
            edit("eventId=\"", "eventIdX=\""),
            edit(
                "<qn:report index=\"1\" revision=\"1\"",
                "<qn:report index=\"1\"",
            ),
            edit("kind=\"initial\"", "kind=\"odd\""),
            edit("status=\"open\" nPicks", "status=\"odd\" nPicks"),
            edit("<phaseHint>P</phaseHint>", "<phaseHint>Q</phaseHint>"),
        ];
        let got: Vec<String> = docs
            .iter()
            .map(|d| match parse_auto_event_xml(d) {
                Ok(_) => "ok".to_owned(),
                Err(e) => e.to_string(),
            })
            .collect();
        let want = [
            "no qn:monitor element: not an automatic event XML",
            "unclosed XML element <unclosed>",
            "XML parse error: ill-formed document: expected `</a>`, but `</b>` was found",
            "unknown XML entity &nope;",
            "invalid XML char ref: invalid character reference: `55296` is not a valid codepoint",
            "qn:monitor missing valid status attribute",
            "qn:monitor missing valid revision attribute",
            "qn:monitor missing eventId attribute",
            "qn:report missing revision attribute",
            "qn:report missing valid kind attribute",
            "qn:report missing valid status attribute",
            "pick missing valid phaseHint",
        ]
        .map(|m| format!("unsupported document: {m}"));
        assert_eq!(got, want, "{got:#?}");
    }
}
