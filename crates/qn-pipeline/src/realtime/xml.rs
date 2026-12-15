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

use qn_core::{
    Arrival, Epoch, Event, Hypocenter, MagType, Magnitude, Nslc, Onset, Origin, Phase, Pick,
    PickSource, Polarity, StationId, StationMagnitude, geo, time,
};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event as XmlEvent};

use super::{AutoEvent, EventStatus, ReportKind, RevisionRecord};
use crate::error::{PipelineError, Result};

const QUAKEML_NS: &str = "http://quakeml.org/xmlns/quakeml/1.2";
const BED_NS: &str = "http://quakeml.org/xmlns/bed/1.2";
const QN_NS: &str = "http://quakeneko.exptech.dev/xmlns/quakeneko/1.0";
const TAIPEI_OFFSET_S: f64 = 8.0 * 3600.0;

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

fn rid(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.~*()+?=#;".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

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

fn mag_type_str(t: MagType) -> &'static str {
    match t {
        MagType::ML => "ML",
        MagType::MlStar => "ML*",
        MagType::Md => "Md",
        MagType::Mw => "Mw",
        MagType::MwStar => "Mw*",
        MagType::Mpd => "Mpd",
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
        PickSource::StaLta => "stalta".into(),
        PickSource::Ml(name) => format!("ml:{name}"),
    }
}

fn parse_source(s: &str) -> PickSource {
    match s.trim() {
        "manual" => PickSource::Manual,
        "stalta" => PickSource::StaLta,
        other => {
            if let Some(name) = other.strip_prefix("ml:") {
                PickSource::Ml(name.to_string())
            } else {
                PickSource::Ml(other.to_string())
            }
        }
    }
}

fn preferred_mag_value(mags: &[Magnitude]) -> Option<(MagType, f64)> {
    mags.iter()
        .find(|m| m.mag_type == MagType::ML && m.value.is_finite())
        .or_else(|| mags.iter().find(|m| m.value.is_finite()))
        .map(|m| (m.mag_type, m.value))
}

fn simple(out: &mut String, indent: &str, name: &str, value: impl std::fmt::Display) {
    let _ = writeln!(out, "{indent}<{name}>{}</{name}>", esc(&value.to_string()));
}

fn quantity(out: &mut String, indent: &str, name: &str, value: f64, unc: Option<f64>) {
    if !value.is_finite() {
        return;
    }
    let _ = write!(out, "{indent}<{name}><value>{value}</value>");
    if let Some(u) = unc.filter(|u| u.is_finite() && *u >= 0.0) {
        let _ = write!(out, "<uncertainty>{u}</uncertainty>");
    }
    let _ = writeln!(out, "</{name}>");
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
    let i1 = "      ";
    let i2 = "        ";
    let i3 = "          ";
    let h = &o.hypo;
    let km_deg = geo::KM_PER_DEG;

    let _ = writeln!(out, "{i1}<origin publicID=\"{origin_id}\">");
    if h.time.is_finite() {
        let _ = writeln!(
            out,
            "{i2}<time><value>{}</value><qn:epoch>{}</qn:epoch></time>",
            iso_utc(h.time),
            fmt_f64(h.time)
        );
    }
    quantity(out, i2, "latitude", h.lat, None);
    quantity(out, i2, "longitude", h.lon, None);
    quantity(
        out,
        i2,
        "depth",
        h.depth_km * 1000.0,
        o.erz_km.is_finite().then_some(o.erz_km * 1000.0),
    );
    if h.depth_km.is_finite() {
        simple(out, i2, "qn:depthKm", fmt_f64(h.depth_km));
    }
    simple(
        out,
        i2,
        "depthType",
        if o.depth_fixed {
            "operator assigned"
        } else {
            "from location"
        },
    );
    if !o.method.is_empty() {
        simple(
            out,
            i2,
            "methodID",
            format!("smi:local/quakeneko/method/{}", rid(&o.method)),
        );
    } else {
        simple(
            out,
            i2,
            "methodID",
            "smi:local/quakeneko/method/hypo71_geiger",
        );
    }
    let _ = write!(
        out,
        "{i2}<qn:solver converged=\"{}\" iterations=\"{}\"",
        o.converged, o.iterations
    );
    if !o.method.is_empty() {
        let _ = write!(out, " method=\"{}\"", esc(&o.method));
    }
    let _ = writeln!(out, "/>");
    if !o.velocity_model.is_empty() {
        simple(
            out,
            i2,
            "earthModelID",
            format!("smi:local/quakeneko/model/{}", rid(&o.velocity_model)),
        );
        simple(out, i2, "qn:velocityModel", &o.velocity_model);
    }

    let _ = writeln!(out, "{i2}<quality>");
    if include_arrivals {
        // Distance summary stats (associated stations, max/median distance in deg).
        let mut assoc_stations: Vec<(&str, &str)> = o
            .arrivals
            .iter()
            .map(|a| (a.nslc.net.as_str(), a.nslc.sta.as_str()))
            .collect();
        assoc_stations.sort_unstable();
        assoc_stations.dedup();
        let mut dists: Vec<f64> = o
            .arrivals
            .iter()
            .filter(|a| a.used && a.distance_km.is_finite())
            .map(|a| a.distance_km)
            .collect();
        dists.sort_by(f64::total_cmp);

        simple(out, i3, "associatedPhaseCount", o.arrivals.len());
        simple(out, i3, "usedPhaseCount", o.n_phases());
        simple(out, i3, "associatedStationCount", assoc_stations.len());
        simple(out, i3, "usedStationCount", o.n_stations);
        if o.rms.is_finite() {
            simple(out, i3, "standardError", fmt_f64(o.rms));
        }
        if o.gap_deg.is_finite() {
            simple(out, i3, "azimuthalGap", fmt_f64(o.gap_deg));
        }
        if o.dmin_km.is_finite() {
            simple(out, i3, "minimumDistance", fmt_f64(o.dmin_km / km_deg));
            simple(out, i3, "qn:dminKm", fmt_f64(o.dmin_km));
        }
        if let Some(&dmax) = dists.last() {
            simple(out, i3, "maximumDistance", fmt_f64(dmax / km_deg));
        }
        if !dists.is_empty() {
            let med = dists[dists.len() / 2];
            simple(out, i3, "medianDistance", fmt_f64(med / km_deg));
        }
    } else {
        simple(out, i3, "usedPhaseCount", o.n_phases());
        simple(out, i3, "usedStationCount", o.n_stations);
        if o.rms.is_finite() {
            simple(out, i3, "standardError", fmt_f64(o.rms));
        }
        if o.gap_deg.is_finite() {
            simple(out, i3, "azimuthalGap", fmt_f64(o.gap_deg));
        }
        if o.dmin_km.is_finite() {
            simple(out, i3, "minimumDistance", fmt_f64(o.dmin_km / km_deg));
            simple(out, i3, "qn:dminKm", fmt_f64(o.dmin_km));
        }
    }
    simple(out, i3, "qn:nP", o.n_p);
    simple(out, i3, "qn:nS", o.n_s);
    if o.quality.is_ascii_alphabetic() {
        simple(out, i3, "qn:hypo71Quality", o.quality);
    }
    if o.quality_fit.is_ascii_alphabetic() {
        simple(out, i3, "qn:qualityFit", o.quality_fit);
    }
    if o.quality_geometry.is_ascii_alphabetic() {
        simple(out, i3, "qn:qualityGeometry", o.quality_geometry);
    }
    let _ = writeln!(out, "{i2}</quality>");

    if o.erh_km.is_finite() || o.erz_km.is_finite() {
        let _ = writeln!(out, "{i2}<originUncertainty>");
        if o.erh_km.is_finite() {
            simple(out, i3, "horizontalUncertainty", fmt_f64(o.erh_km * 1000.0));
            simple(out, i3, "preferredDescription", "horizontal uncertainty");
            simple(out, i3, "qn:erhKm", fmt_f64(o.erh_km));
        }
        if o.erz_km.is_finite() {
            simple(out, i3, "qn:erzKm", fmt_f64(o.erz_km));
        }
        let _ = writeln!(out, "{i2}</originUncertainty>");
    }

    let manual = picks.iter().any(|p| p.source == PickSource::Manual);
    simple(
        out,
        i2,
        "evaluationMode",
        if manual { "manual" } else { "automatic" },
    );
    simple(
        out,
        i2,
        "evaluationStatus",
        match status {
            EventStatus::Open => "preliminary",
            EventStatus::Final => "final",
            EventStatus::Withdrawn => "rejected",
        },
    );
    let _ = writeln!(out, "{i2}<creationInfo>");
    simple(out, i3, "agencyID", "QuakeNeko");
    if reported_at.is_finite() {
        simple(out, i3, "creationTime", iso_utc(reported_at));
    }
    simple(out, i3, "version", version_label);
    let _ = writeln!(out, "{i2}</creationInfo>");

    if include_arrivals {
        for (k, a) in o.arrivals.iter().enumerate() {
            let _ = writeln!(
                out,
                "{i2}<arrival publicID=\"{base}/arrival/{version_label}/{k}\">"
            );
            simple(out, i3, "pickID", format!("{base}/pick/{}", a.pick_index));
            if let Some(ph) = a.phase {
                simple(out, i3, "phase", ph);
            } else if let Some(p) = picks.get(a.pick_index) {
                simple(out, i3, "phase", p.phase);
            }
            if a.azimuth.is_finite() {
                simple(out, i3, "azimuth", fmt_f64(a.azimuth));
            }
            if a.distance_km.is_finite() {
                simple(out, i3, "distance", fmt_f64(a.distance_km / km_deg));
                simple(out, i3, "qn:distanceKm", fmt_f64(a.distance_km));
            }
            quantity(out, i3, "takeoffAngle", a.takeoff, None);
            if a.travel_time.is_finite() {
                simple(out, i3, "qn:travelTimeSec", fmt_f64(a.travel_time));
            }
            if a.residual.is_finite() {
                simple(out, i3, "timeResidual", fmt_f64(a.residual));
            }
            simple(
                out,
                i3,
                "timeWeight",
                fmt_f64(if a.used { a.weight } else { 0.0 }),
            );
            let _ = write!(
                out,
                "{i3}<qn:arrivalMeta pickIndex=\"{}\" nslc=\"{}\" used=\"{}\"",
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
            let _ = writeln!(out, "{i2}</arrival>");
        }
    }
    let _ = writeln!(out, "{i1}</origin>");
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
    let pref_origin_id = format!("{base}/origin/{rev_tag}");
    let i1 = "      ";
    let i2 = "        ";
    let i3 = "          ";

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
    simple(&mut out, i1, "agencyID", "QuakeNeko");
    simple(
        &mut out,
        i1,
        "author",
        format!("qn-pipeline {}", env!("CARGO_PKG_VERSION")),
    );
    if e.updated_at.is_finite() {
        simple(&mut out, i1, "creationTime", iso_utc(e.updated_at));
    }
    simple(&mut out, i1, "version", &rev_tag);
    let _ = writeln!(out, "    </creationInfo>");

    let _ = writeln!(out, "    <event publicID=\"{base}\">");
    if e.event.origin.is_some() {
        simple(&mut out, i1, "preferredOriginID", &pref_origin_id);
    }
    if let Some(m) = e.event.preferred_magnitude()
        && let Some(k) = e.event.magnitudes.iter().position(|x| std::ptr::eq(x, m))
    {
        simple(
            &mut out,
            i1,
            "preferredMagnitudeID",
            format!("{base}/magnitude/{rev_tag}/{k}"),
        );
    }
    simple(
        &mut out,
        i1,
        "type",
        if e.status == EventStatus::Withdrawn {
            "not existing"
        } else {
            "earthquake"
        },
    );
    simple(
        &mut out,
        i1,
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
            "{i1}<comment><text>{}</text></comment>",
            esc(e.event.comment.trim())
        );
    }

    // Monitor metadata & local/UTC timestamps.
    let _ = write!(
        out,
        "{i1}<qn:monitor eventId=\"{}\" status=\"{}\" revision=\"{}\" reportCount=\"{}\"",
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
        simple(&mut out, i2, "qn:createdAtLocal", iso_local(e.created_at));
    }
    if e.updated_at.is_finite() {
        simple(&mut out, i2, "qn:updatedAtLocal", iso_local(e.updated_at));
    }
    let _ = writeln!(out, "{i1}</qn:monitor>");

    if let Some(cmt) = &e.event.cmt {
        let _ = writeln!(
            out,
            "{i1}<qn:cmt mw=\"{:.3}\" m0=\"{:.6e}\" dc=\"{:.4}\" vr=\"{:.4}\" quality=\"{}\" nSta=\"{}\" nComp=\"{}\" lat=\"{:.4}\" lon=\"{:.4}\" depthKm=\"{:.2}\" shiftS=\"{:.2}\" bandLo=\"{}\" bandHi=\"{}\">",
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
            "{i2}<qn:nodalPlane index=\"1\" strike=\"{:.1}\" dip=\"{:.1}\" rake=\"{:.1}\"/>",
            cmt.plane1.strike, cmt.plane1.dip, cmt.plane1.rake
        );
        let _ = writeln!(
            out,
            "{i2}<qn:nodalPlane index=\"2\" strike=\"{:.1}\" dip=\"{:.1}\" rake=\"{:.1}\"/>",
            cmt.plane2.strike, cmt.plane2.dip, cmt.plane2.rake
        );
        let _ = writeln!(
            out,
            "{i2}<qn:momentTensor nn=\"{:.6e}\" ee=\"{:.6e}\" dd=\"{:.6e}\" ne=\"{:.6e}\" nd=\"{:.6e}\" ed=\"{:.6e}\"/>",
            cmt.mt[0], cmt.mt[1], cmt.mt[2], cmt.mt[3], cmt.mt[4], cmt.mt[5]
        );
        let _ = writeln!(out, "{i1}</qn:cmt>");
    }

    // Complete revision bulletin (初報 / 更正報 / 最終報 / 撤銷報 + deltas).
    if !e.revisions.is_empty() {
        let _ = writeln!(out, "{i1}<qn:revisions count=\"{}\">", e.revisions.len());
        let mut prev_rep: Option<&RevisionRecord> = None;
        for (idx, rep) in e.revisions.iter().enumerate() {
            let _ = write!(
                out,
                "{i2}<qn:report index=\"{}\" revision=\"{}\" kind=\"{}\" label=\"{}\" status=\"{}\" nPicks=\"{}\"",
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
                let h = &o.hypo;
                let _ = write!(out, "{i3}<qn:origin");
                if h.time.is_finite() {
                    let _ = write!(
                        out,
                        " time=\"{}\" timeEpoch=\"{}\" timeLocal=\"{}\"",
                        iso_utc(h.time),
                        fmt_f64(h.time),
                        iso_local(h.time)
                    );
                }
                attr_opt_f64(&mut out, "lat", h.lat);
                attr_opt_f64(&mut out, "lon", h.lon);
                attr_opt_f64(&mut out, "depthKm", h.depth_km);
                let _ = write!(out, " depthFixed=\"{}\"", o.depth_fixed);
                attr_opt_f64(&mut out, "rms", o.rms);
                attr_opt_f64(&mut out, "erhKm", o.erh_km);
                attr_opt_f64(&mut out, "erzKm", o.erz_km);
                attr_opt_f64(&mut out, "gapDeg", o.gap_deg);
                attr_opt_f64(&mut out, "dminKm", o.dmin_km);
                attr_quality_char(&mut out, "quality", o.quality);
                attr_quality_char(&mut out, "qualityFit", o.quality_fit);
                attr_quality_char(&mut out, "qualityGeometry", o.quality_geometry);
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
            if !rep.magnitudes.is_empty() {
                let _ = writeln!(out, "{i3}<qn:magnitudes>");
                for m in &rep.magnitudes {
                    let _ = write!(
                        out,
                        "            <qn:magnitude type=\"{}\" stationCount=\"{}\"",
                        mag_type_str(m.mag_type),
                        m.n_used()
                    );
                    attr_opt_f64(&mut out, "value", m.value);
                    attr_opt_f64(&mut out, "uncertainty", m.uncertainty);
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
                            attr_opt_f64(&mut out, "value", sm.value);
                            attr_opt_f64(&mut out, "amplitude", sm.amplitude);
                            if let Some(period) = sm.period.filter(|v| v.is_finite()) {
                                let _ = write!(out, " period=\"{period}\"");
                            }
                            attr_opt_f64(&mut out, "distanceKm", sm.distance_km);
                            let _ = writeln!(out, "/>");
                        }
                        let _ = writeln!(out, "            </qn:magnitude>");
                    }
                }
                let _ = writeln!(out, "{i3}</qn:magnitudes>");
            }
            // Delta vs previous report for every revision / final report.
            if let (Some(prev), Some(curr_o)) = (prev_rep, &rep.origin)
                && let Some(prev_o) = &prev.origin
            {
                let _ = write!(out, "{i3}<qn:delta");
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
                    preferred_mag_value(&rep.magnitudes),
                    preferred_mag_value(&prev.magnitudes),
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
            let _ = writeln!(out, "{i2}</qn:report>");
            prev_rep = Some(rep);
        }
        let _ = writeln!(out, "{i1}</qn:revisions>");
    }

    // All picks.
    for (k, p) in e.event.picks.iter().enumerate() {
        let _ = writeln!(out, "{i1}<pick publicID=\"{base}/pick/{k}\">");
        let unc = (p.uncertainty.is_finite() && p.uncertainty > 0.0).then_some(p.uncertainty);
        let _ = write!(out, "{i2}<time>");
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
            "{i2}<waveformID networkCode=\"{}\" stationCode=\"{}\" locationCode=\"{}\" channelCode=\"{}\"/>",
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
        simple(&mut out, i2, "onset", onset);
        simple(&mut out, i2, "phaseHint", p.phase);
        match p.polarity {
            Polarity::Up => simple(&mut out, i2, "polarity", "positive"),
            Polarity::Down => simple(&mut out, i2, "polarity", "negative"),
            Polarity::Unknown => {}
        }
        let (mode, method) = match &p.source {
            PickSource::Manual => ("manual", None),
            PickSource::StaLta => ("automatic", Some("sta_lta_aic".to_owned())),
            PickSource::Ml(m) => ("automatic", Some(rid(m))),
        };
        if let Some(m) = method {
            simple(
                &mut out,
                i2,
                "methodID",
                format!("smi:local/quakeneko/method/{m}"),
            );
        }
        simple(&mut out, i2, "evaluationMode", mode);
        simple(
            &mut out,
            i2,
            "evaluationStatus",
            if e.status == EventStatus::Final {
                "final"
            } else {
                "preliminary"
            },
        );
        let _ = write!(
            out,
            "{i2}<qn:pickMeta source=\"{}\" weightCode=\"{}\"",
            esc(&source_str(&p.source)),
            p.weight
        );
        if let Some(prob) = p.probability.filter(|v| v.is_finite()) {
            let _ = write!(out, " probability=\"{prob}\"");
        }
        let _ = writeln!(out, "/>");
        let _ = writeln!(out, "{i1}</pick>");
    }

    // Preferred current origin with full arrivals.
    if let Some(o) = &e.event.origin {
        write_origin_xml(
            &mut out,
            o,
            &OriginXmlCtx {
                base: &base,
                origin_id: &pref_origin_id,
                picks: &e.event.picks,
                status: e.status,
                version_label: &rev_tag,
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
                    base: &base,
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

    // Magnitudes with stationMagnitudeContribution + stationMagnitude.
    for (k, m) in e.event.magnitudes.iter().enumerate() {
        let mag_id = format!("{base}/magnitude/{rev_tag}/{k}");
        let _ = writeln!(out, "{i1}<magnitude publicID=\"{mag_id}\">");
        quantity(&mut out, i2, "mag", m.value, Some(m.uncertainty));
        simple(&mut out, i2, "type", mag_type_str(m.mag_type));
        if e.event.origin.is_some() {
            simple(&mut out, i2, "originID", &pref_origin_id);
        }
        simple(&mut out, i2, "stationCount", m.n_used());
        simple(
            &mut out,
            i2,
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
            let _ = writeln!(out, "{i2}<stationMagnitudeContribution>");
            simple(
                &mut out,
                i3,
                "stationMagnitudeID",
                format!("{mag_id}/station/{j}"),
            );
            simple(&mut out, i3, "weight", if sm.used { "1" } else { "0" });
            let _ = writeln!(out, "{i2}</stationMagnitudeContribution>");
        }
        let _ = writeln!(out, "{i1}</magnitude>");
    }

    for (k, m) in e.event.magnitudes.iter().enumerate() {
        let mag_id = format!("{base}/magnitude/{rev_tag}/{k}");
        for (j, sm) in m.station_magnitudes.iter().enumerate() {
            let _ = writeln!(
                out,
                "{i1}<stationMagnitude publicID=\"{mag_id}/station/{j}\">"
            );
            if e.event.origin.is_some() {
                simple(&mut out, i2, "originID", &pref_origin_id);
            }
            quantity(&mut out, i2, "mag", sm.value, None);
            simple(&mut out, i2, "type", mag_type_str(sm.mag_type));
            let _ = writeln!(
                out,
                "{i2}<waveformID networkCode=\"{}\" stationCode=\"{}\" channelCode=\"{}\"/>",
                esc(&sm.station.net),
                esc(&sm.station.sta),
                esc(&sm.channel)
            );
            let _ = write!(
                out,
                "{i2}<qn:stationMagMeta magIndex=\"{k}\" used=\"{}\"",
                sm.used
            );
            attr_opt_f64(&mut out, "amplitude", sm.amplitude);
            if let Some(period) = sm.period.filter(|v| v.is_finite()) {
                let _ = write!(out, " period=\"{period}\"");
            }
            attr_opt_f64(&mut out, "distanceKm", sm.distance_km);
            let _ = writeln!(out, "/>");
            let _ = writeln!(out, "{i1}</stationMagnitude>");
        }
    }

    let _ = writeln!(out, "    </event>");
    let _ = writeln!(out, "  </eventParameters>");
    let _ = writeln!(out, "</q:quakeml>");
    out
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

fn attr_f64(el: &BytesStart<'_>, name: &str) -> Option<f64> {
    attr_str(el, name).and_then(|s| s.parse::<f64>().ok())
}

fn attr_u32(el: &BytesStart<'_>, name: &str) -> Option<u32> {
    attr_str(el, name).and_then(|s| s.parse::<u32>().ok())
}

fn attr_usize(el: &BytesStart<'_>, name: &str) -> Option<usize> {
    attr_str(el, name).and_then(|s| s.parse::<usize>().ok())
}

fn attr_bool(el: &BytesStart<'_>, name: &str) -> Option<bool> {
    attr_str(el, name).and_then(|s| s.parse::<bool>().ok())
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
        arrivals: Vec::new(),
        velocity_model: String::new(),
        method: String::new(),
    }
}

#[derive(Default)]
struct PickBuilder {
    nslc: Nslc,
    phase: Option<Phase>,
    time: f64,
    uncertainty: f64,
    onset: Onset,
    polarity: Polarity,
    source: Option<PickSource>,
    probability: Option<f32>,
    weight: u8,
}

impl PickBuilder {
    fn new() -> Self {
        Self {
            nslc: Nslc::new("", "", "", ""),
            phase: None,
            time: f64::NAN,
            uncertainty: f64::NAN,
            onset: Onset::Impulsive,
            polarity: Polarity::Unknown,
            source: None,
            probability: None,
            weight: 0,
        }
    }
}

#[derive(Default)]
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
}

#[derive(Default)]
struct StationMagBuilder {
    mag_index: Option<usize>,
    station: StationId,
    channel: String,
    mag_type: Option<MagType>,
    value: f64,
    amplitude: f64,
    period: Option<f64>,
    distance_km: f64,
    used: bool,
}

impl StationMagBuilder {
    fn new() -> Self {
        Self {
            mag_index: None,
            station: StationId::new("", ""),
            channel: String::new(),
            mag_type: None,
            value: f64::NAN,
            amplitude: f64::NAN,
            period: None,
            distance_km: f64::NAN,
            used: true,
        }
    }
}

/// Reads an automatic event XML file written by [`auto_event_xml`].
pub fn parse_auto_event_xml(text: &str) -> Result<AutoEvent> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(false);

    let mut path: Vec<String> = Vec::new();
    let mut text_buf = String::new();

    let mut saw_monitor = false;
    let mut event_id = String::new();
    let mut status: Option<EventStatus> = None;
    let mut revision: Option<u32> = None;
    let mut created_at: Epoch = f64::NAN;
    let mut updated_at: Epoch = f64::NAN;
    let mut comment = String::new();
    let mut preferred_origin_id: Option<String> = None;

    let mut revisions: Vec<RevisionRecord> = Vec::new();
    let mut cur_report: Option<RevisionRecord> = None;

    let mut picks: Vec<Pick> = Vec::new();
    let mut cur_pick: Option<PickBuilder> = None;

    let mut origins: Vec<(String, Origin)> = Vec::new();
    let mut cur_origin: Option<(String, Origin)> = None;
    let mut cur_arrival: Option<ArrivalBuilder> = None;

    let mut magnitudes: Vec<Magnitude> = Vec::new();
    let mut cur_mag: Option<Magnitude> = None;

    let mut station_mags: Vec<StationMagBuilder> = Vec::new();
    let mut cur_sm: Option<StationMagBuilder> = None;

    let mut buf = Vec::new();
    let handle_start = |el: &BytesStart<'_>,
                        is_empty: bool,
                        path: &mut Vec<String>,
                        saw_monitor: &mut bool,
                        event_id: &mut String,
                        status: &mut Option<EventStatus>,
                        revision: &mut Option<u32>,
                        created_at: &mut Epoch,
                        updated_at: &mut Epoch,
                        cur_report: &mut Option<RevisionRecord>,
                        cur_pick: &mut Option<PickBuilder>,
                        cur_origin: &mut Option<(String, Origin)>,
                        cur_arrival: &mut Option<ArrivalBuilder>,
                        cur_mag: &mut Option<Magnitude>,
                        cur_sm: &mut Option<StationMagBuilder>|
     -> Result<()> {
        let name = String::from_utf8_lossy(el.name().as_ref()).into_owned();
        let parent = path.last().map(String::as_str).unwrap_or("");
        match name.as_str() {
            "qn:monitor" => {
                *saw_monitor = true;
                if let Some(id) = attr_str(el, "eventId") {
                    *event_id = id;
                }
                *status = attr_str(el, "status").and_then(|s| parse_status(&s));
                *revision = attr_u32(el, "revision");
                if let Some(t) = attr_f64(el, "createdAtEpoch")
                    .or_else(|| attr_str(el, "createdAt").and_then(|s| parse_iso_utc(&s)))
                {
                    *created_at = t;
                }
                if let Some(t) = attr_f64(el, "updatedAtEpoch")
                    .or_else(|| attr_str(el, "updatedAt").and_then(|s| parse_iso_utc(&s)))
                {
                    *updated_at = t;
                }
            }
            "qn:report" => {
                let rev = attr_u32(el, "revision").ok_or_else(|| {
                    PipelineError::Format("qn:report missing revision attribute".into())
                })?;
                let st = attr_str(el, "status")
                    .and_then(|s| parse_status(&s))
                    .ok_or_else(|| {
                        PipelineError::Format("qn:report missing valid status attribute".into())
                    })?;
                let kind = attr_str(el, "kind")
                    .and_then(|s| parse_report_kind(&s))
                    .ok_or_else(|| {
                        PipelineError::Format("qn:report missing valid kind attribute".into())
                    })?;
                let reported_at = attr_f64(el, "reportedAtEpoch")
                    .or_else(|| attr_str(el, "reportedAt").and_then(|s| parse_iso_utc(&s)))
                    .unwrap_or(f64::NAN);
                let n_picks = attr_usize(el, "nPicks").unwrap_or(0);
                *cur_report = Some(RevisionRecord {
                    revision: rev,
                    status: st,
                    kind,
                    reported_at,
                    origin: None,
                    magnitudes: Vec::new(),
                    n_picks,
                });
            }
            "qn:origin" => {
                if let Some(rep) = cur_report.as_mut() {
                    let time = attr_f64(el, "timeEpoch")
                        .or_else(|| attr_str(el, "time").and_then(|s| parse_iso_utc(&s)))
                        .unwrap_or(f64::NAN);
                    rep.origin = Some(Origin {
                        hypo: Hypocenter {
                            time,
                            lat: attr_f64(el, "lat").unwrap_or(f64::NAN),
                            lon: attr_f64(el, "lon").unwrap_or(f64::NAN),
                            depth_km: attr_f64(el, "depthKm").unwrap_or(f64::NAN),
                        },
                        depth_fixed: attr_bool(el, "depthFixed").unwrap_or(false),
                        rms: attr_f64(el, "rms").unwrap_or(f64::NAN),
                        erh_km: attr_f64(el, "erhKm").unwrap_or(f64::NAN),
                        erz_km: attr_f64(el, "erzKm").unwrap_or(f64::NAN),
                        gap_deg: attr_f64(el, "gapDeg").unwrap_or(f64::NAN),
                        dmin_km: attr_f64(el, "dminKm").unwrap_or(f64::NAN),
                        quality: attr_char(el, "quality").unwrap_or(' '),
                        quality_fit: attr_char(el, "qualityFit").unwrap_or(' '),
                        quality_geometry: attr_char(el, "qualityGeometry").unwrap_or(' '),
                        n_stations: attr_usize(el, "nStations").unwrap_or(0),
                        n_p: attr_usize(el, "nP").unwrap_or(0),
                        n_s: attr_usize(el, "nS").unwrap_or(0),
                        iterations: attr_usize(el, "iterations").unwrap_or(0),
                        converged: attr_bool(el, "converged").unwrap_or(false),
                        velocity_model: attr_str(el, "velocityModel").unwrap_or_default(),
                        method: attr_str(el, "method").unwrap_or_default(),
                        arrivals: Vec::new(),
                    });
                }
            }
            "qn:solver" => {
                if let Some((_, o)) = cur_origin.as_mut() {
                    if let Some(c) = attr_bool(el, "converged") {
                        o.converged = c;
                    }
                    if let Some(it) = attr_usize(el, "iterations") {
                        o.iterations = it;
                    }
                    if let Some(m) = attr_str(el, "method") {
                        o.method = m;
                    }
                }
            }
            "qn:magnitude" => {
                if let Some(rep) = cur_report.as_mut()
                    && let Some(mt) = attr_str(el, "type").and_then(|s| parse_mag_type(&s))
                {
                    rep.magnitudes.push(Magnitude {
                        mag_type: mt,
                        value: attr_f64(el, "value").unwrap_or(f64::NAN),
                        uncertainty: attr_f64(el, "uncertainty").unwrap_or(f64::NAN),
                        station_magnitudes: Vec::new(),
                    });
                }
            }
            "qn:stationMag" => {
                if let Some(rep) = cur_report.as_mut()
                    && let Some(m) = rep.magnitudes.last_mut()
                {
                    let net = attr_str(el, "network").unwrap_or_default();
                    let sta = attr_str(el, "station").unwrap_or_default();
                    m.station_magnitudes.push(StationMagnitude {
                        station: StationId::new(&net, &sta),
                        channel: attr_str(el, "channel").unwrap_or_default(),
                        mag_type: m.mag_type,
                        value: attr_f64(el, "value").unwrap_or(f64::NAN),
                        amplitude: attr_f64(el, "amplitude").unwrap_or(f64::NAN),
                        period: attr_f64(el, "period"),
                        distance_km: attr_f64(el, "distanceKm").unwrap_or(f64::NAN),
                        used: attr_bool(el, "used").unwrap_or(true),
                    });
                }
            }
            "pick" if parent == "event" => {
                *cur_pick = Some(PickBuilder::new());
            }
            "waveformID" => {
                if let Some(p) = cur_pick.as_mut() {
                    let net = attr_str(el, "networkCode").unwrap_or_default();
                    let sta = attr_str(el, "stationCode").unwrap_or_default();
                    let loc = attr_str(el, "locationCode").unwrap_or_default();
                    let cha = attr_str(el, "channelCode").unwrap_or_default();
                    p.nslc = Nslc::new(&net, &sta, &loc, &cha);
                } else if let Some(sm) = cur_sm.as_mut() {
                    let net = attr_str(el, "networkCode").unwrap_or_default();
                    let sta = attr_str(el, "stationCode").unwrap_or_default();
                    sm.station = StationId::new(&net, &sta);
                    sm.channel = attr_str(el, "channelCode").unwrap_or_default();
                }
            }
            "qn:pickMeta" => {
                if let Some(p) = cur_pick.as_mut() {
                    if let Some(s) = attr_str(el, "source") {
                        p.source = Some(parse_source(&s));
                    }
                    if let Some(w) = attr_u32(el, "weightCode") {
                        p.weight = w as u8;
                    }
                    p.probability = attr_f64(el, "probability").map(|v| v as f32);
                }
            }
            "origin" if parent == "event" => {
                let oid = attr_str(el, "publicID").unwrap_or_default();
                *cur_origin = Some((oid, empty_origin()));
            }
            "arrival" if parent == "origin" => {
                *cur_arrival = Some(ArrivalBuilder::new());
            }
            "qn:arrivalMeta" => {
                if let Some(a) = cur_arrival.as_mut() {
                    a.pick_index = attr_usize(el, "pickIndex");
                    if let Some(nslc) = attr_str(el, "nslc").and_then(|s| Nslc::parse(&s)) {
                        a.nslc = Some(nslc);
                    }
                    a.used = attr_bool(el, "used");
                    if let Some(w) = attr_f64(el, "weight") {
                        a.weight = w;
                    }
                    if let Some(tt) = attr_f64(el, "travelTime") {
                        a.travel_time = tt;
                    }
                    if let Some(ph) = attr_str(el, "explicitPhase").and_then(|s| parse_phase(&s)) {
                        a.explicit_phase = Some(ph);
                    }
                }
            }
            "magnitude" if parent == "event" => {
                *cur_mag = Some(Magnitude {
                    mag_type: MagType::ML,
                    value: f64::NAN,
                    uncertainty: f64::NAN,
                    station_magnitudes: Vec::new(),
                });
            }
            "stationMagnitude" if parent == "event" => {
                *cur_sm = Some(StationMagBuilder::new());
            }
            "qn:stationMagMeta" => {
                if let Some(sm) = cur_sm.as_mut() {
                    sm.mag_index = attr_usize(el, "magIndex");
                    if let Some(u) = attr_bool(el, "used") {
                        sm.used = u;
                    }
                    if let Some(amp) = attr_f64(el, "amplitude") {
                        sm.amplitude = amp;
                    }
                    sm.period = attr_f64(el, "period");
                    if let Some(d) = attr_f64(el, "distanceKm") {
                        sm.distance_km = d;
                    }
                }
            }
            _ => {}
        }
        if !is_empty {
            path.push(name);
        }
        Ok(())
    };

    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(XmlEvent::Start(ref el)) => {
                text_buf.clear();
                handle_start(
                    el,
                    false,
                    &mut path,
                    &mut saw_monitor,
                    &mut event_id,
                    &mut status,
                    &mut revision,
                    &mut created_at,
                    &mut updated_at,
                    &mut cur_report,
                    &mut cur_pick,
                    &mut cur_origin,
                    &mut cur_arrival,
                    &mut cur_mag,
                    &mut cur_sm,
                )?;
            }
            Ok(XmlEvent::Empty(ref el)) => {
                handle_start(
                    el,
                    true,
                    &mut path,
                    &mut saw_monitor,
                    &mut event_id,
                    &mut status,
                    &mut revision,
                    &mut created_at,
                    &mut updated_at,
                    &mut cur_report,
                    &mut cur_pick,
                    &mut cur_origin,
                    &mut cur_arrival,
                    &mut cur_mag,
                    &mut cur_sm,
                )?;
            }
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
                let popped = path.pop();
                if popped.as_deref() != Some(name.as_str()) {
                    return Err(PipelineError::Format(format!(
                        "mismatched closing tag </{name}>"
                    )));
                }
                let parent = path.last().map(String::as_str).unwrap_or("");
                let grand = if path.len() >= 2 {
                    path[path.len() - 2].as_str()
                } else {
                    ""
                };
                let val = text_buf.trim();

                match name.as_str() {
                    "preferredOriginID" if parent == "event" => {
                        if !val.is_empty() {
                            preferred_origin_id = Some(val.to_string());
                        }
                    }
                    "text" if parent == "comment" && grand == "event" => {
                        comment = val.to_string();
                    }
                    "qn:report" => {
                        if let Some(rep) = cur_report.take() {
                            revisions.push(rep);
                        }
                    }
                    // Pick sub-elements
                    "value" if parent == "time" && grand == "pick" => {
                        if let Some(p) = cur_pick.as_mut()
                            && !p.time.is_finite()
                            && let Some(t) = parse_iso_utc(val)
                        {
                            p.time = t;
                        }
                    }
                    "qn:epoch" if parent == "time" && grand == "pick" => {
                        if let Some(p) = cur_pick.as_mut()
                            && let Ok(t) = val.parse::<f64>()
                        {
                            p.time = t;
                        }
                    }
                    "uncertainty" if parent == "time" && grand == "pick" => {
                        if let Some(p) = cur_pick.as_mut()
                            && let Ok(u) = val.parse::<f64>()
                        {
                            p.uncertainty = u;
                        }
                    }
                    "onset" if parent == "pick" => {
                        if let Some(p) = cur_pick.as_mut() {
                            p.onset = match val {
                                "impulsive" => Onset::Impulsive,
                                "emergent" => Onset::Emergent,
                                "questionable" => Onset::Questionable,
                                _ => Onset::Impulsive,
                            };
                        }
                    }
                    "phaseHint" if parent == "pick" => {
                        if let Some(p) = cur_pick.as_mut() {
                            p.phase = parse_phase(val);
                        }
                    }
                    "polarity" if parent == "pick" => {
                        if let Some(p) = cur_pick.as_mut() {
                            p.polarity = match val {
                                "positive" => Polarity::Up,
                                "negative" => Polarity::Down,
                                _ => Polarity::Unknown,
                            };
                        }
                    }
                    "evaluationMode" if parent == "pick" => {
                        if let Some(p) = cur_pick.as_mut()
                            && p.source.is_none()
                        {
                            p.source = Some(if val == "manual" {
                                PickSource::Manual
                            } else {
                                PickSource::Ml("PhaseNet".into())
                            });
                        }
                    }
                    "pick" if parent == "event" => {
                        if let Some(pb) = cur_pick.take() {
                            let phase = pb.phase.ok_or_else(|| {
                                PipelineError::Format("pick missing valid phaseHint".into())
                            })?;
                            picks.push(Pick {
                                nslc: pb.nslc,
                                phase,
                                time: pb.time,
                                uncertainty: pb.uncertainty,
                                weight: pb.weight,
                                polarity: pb.polarity,
                                onset: pb.onset,
                                source: pb.source.unwrap_or(PickSource::Manual),
                                probability: pb.probability,
                                snr: None,
                            });
                        }
                    }
                    // Origin sub-elements
                    "value" if parent == "time" && grand == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && !o.hypo.time.is_finite()
                            && let Some(t) = parse_iso_utc(val)
                        {
                            o.hypo.time = t;
                        }
                    }
                    "qn:epoch" if parent == "time" && grand == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(t) = val.parse::<f64>()
                        {
                            o.hypo.time = t;
                        }
                    }
                    "value" if parent == "latitude" && grand == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.hypo.lat = v;
                        }
                    }
                    "value" if parent == "longitude" && grand == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.hypo.lon = v;
                        }
                    }
                    "value" if parent == "depth" && grand == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && !o.hypo.depth_km.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.hypo.depth_km = v / 1000.0;
                        }
                    }
                    "uncertainty" if parent == "depth" && grand == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && !o.erz_km.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.erz_km = v / 1000.0;
                        }
                    }
                    "qn:depthKm" if parent == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.hypo.depth_km = v;
                        }
                    }
                    "depthType" if parent == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut() {
                            o.depth_fixed = val == "operator assigned";
                        }
                    }
                    "qn:velocityModel" if parent == "origin" => {
                        if let Some((_, o)) = cur_origin.as_mut() {
                            o.velocity_model = val.to_string();
                        }
                    }
                    "usedStationCount" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(n) = val.parse::<usize>()
                        {
                            o.n_stations = n;
                        }
                    }
                    "standardError" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.rms = v;
                        }
                    }
                    "azimuthalGap" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.gap_deg = v;
                        }
                    }
                    "minimumDistance" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && !o.dmin_km.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.dmin_km = v * geo::KM_PER_DEG;
                        }
                    }
                    "qn:dminKm" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.dmin_km = v;
                        }
                    }
                    "qn:nP" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(n) = val.parse::<usize>()
                        {
                            o.n_p = n;
                        }
                    }
                    "qn:nS" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(n) = val.parse::<usize>()
                        {
                            o.n_s = n;
                        }
                    }
                    "qn:hypo71Quality" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Some(c) = val.chars().next()
                        {
                            o.quality = c;
                        }
                    }
                    "qn:qualityFit" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Some(c) = val.chars().next()
                        {
                            o.quality_fit = c;
                        }
                    }
                    "qn:qualityGeometry" if parent == "quality" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Some(c) = val.chars().next()
                        {
                            o.quality_geometry = c;
                        }
                    }
                    "horizontalUncertainty" if parent == "originUncertainty" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && !o.erh_km.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.erh_km = v / 1000.0;
                        }
                    }
                    "qn:erhKm" if parent == "originUncertainty" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.erh_km = v;
                        }
                    }
                    "qn:erzKm" if parent == "originUncertainty" => {
                        if let Some((_, o)) = cur_origin.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            o.erz_km = v;
                        }
                    }
                    // Arrival sub-elements
                    "phase" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut() {
                            a.phase = parse_phase(val);
                        }
                    }
                    "azimuth" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.azimuth = v;
                        }
                    }
                    "distance" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && !a.distance_km.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.distance_km = v * geo::KM_PER_DEG;
                        }
                    }
                    "qn:distanceKm" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.distance_km = v;
                        }
                    }
                    "value" if parent == "takeoffAngle" && grand == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.takeoff = v;
                        }
                    }
                    "qn:travelTimeSec" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && !a.travel_time.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.travel_time = v;
                        }
                    }
                    "timeResidual" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.residual = v;
                        }
                    }
                    "timeWeight" if parent == "arrival" => {
                        if let Some(a) = cur_arrival.as_mut()
                            && !a.weight.is_finite()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            a.weight = v;
                        }
                    }
                    "arrival" if parent == "origin" => {
                        if let Some(ab) = cur_arrival.take()
                            && let Some((_, o)) = cur_origin.as_mut()
                        {
                            let idx = ab.pick_index.unwrap_or(0);
                            let nslc = ab.nslc.unwrap_or_else(|| {
                                picks
                                    .get(idx)
                                    .map_or_else(|| Nslc::new("", "", "", ""), |p| p.nslc.clone())
                            });
                            let used = ab.used.unwrap_or(ab.weight > 0.0);
                            o.arrivals.push(Arrival {
                                pick_index: idx,
                                nslc,
                                phase: ab.explicit_phase.or(ab.phase),
                                distance_km: ab.distance_km,
                                azimuth: ab.azimuth,
                                takeoff: ab.takeoff,
                                travel_time: ab.travel_time,
                                residual: ab.residual,
                                weight: if ab.weight.is_finite() {
                                    ab.weight
                                } else {
                                    0.0
                                },
                                used,
                            });
                        }
                    }
                    "origin" if parent == "event" => {
                        if let Some(o) = cur_origin.take() {
                            origins.push(o);
                        }
                    }
                    // Magnitude sub-elements
                    "value" if parent == "mag" && grand == "magnitude" => {
                        if let Some(m) = cur_mag.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            m.value = v;
                        }
                    }
                    "uncertainty" if parent == "mag" && grand == "magnitude" => {
                        if let Some(m) = cur_mag.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            m.uncertainty = v;
                        }
                    }
                    "type" if parent == "magnitude" => {
                        if let Some(m) = cur_mag.as_mut()
                            && let Some(mt) = parse_mag_type(val)
                        {
                            m.mag_type = mt;
                        }
                    }
                    "magnitude" if parent == "event" => {
                        if let Some(m) = cur_mag.take() {
                            magnitudes.push(m);
                        }
                    }
                    // StationMagnitude sub-elements
                    "value" if parent == "mag" && grand == "stationMagnitude" => {
                        if let Some(sm) = cur_sm.as_mut()
                            && let Ok(v) = val.parse::<f64>()
                        {
                            sm.value = v;
                        }
                    }
                    "type" if parent == "stationMagnitude" => {
                        if let Some(sm) = cur_sm.as_mut()
                            && let Some(mt) = parse_mag_type(val)
                        {
                            sm.mag_type = Some(mt);
                        }
                    }
                    "stationMagnitude" if parent == "event" => {
                        if let Some(sm) = cur_sm.take() {
                            station_mags.push(sm);
                        }
                    }
                    _ => {}
                }
                text_buf.clear();
            }
            Ok(XmlEvent::Eof) => break,
            Err(err) => {
                return Err(PipelineError::Format(format!("XML parse error: {err}")));
            }
            _ => {}
        }
    }

    if !path.is_empty() {
        return Err(PipelineError::Format(format!(
            "unclosed XML element <{}>",
            path.last().unwrap()
        )));
    }
    if !saw_monitor {
        return Err(PipelineError::Format(
            "no qn:monitor element: not an automatic event XML".into(),
        ));
    }
    let status = status
        .ok_or_else(|| PipelineError::Format("qn:monitor missing valid status attribute".into()))?;
    let revision = revision.ok_or_else(|| {
        PipelineError::Format("qn:monitor missing valid revision attribute".into())
    })?;
    if event_id.is_empty() {
        return Err(PipelineError::Format(
            "qn:monitor missing eventId attribute".into(),
        ));
    }

    // Attach station magnitudes back onto their parent Magnitude.
    for sm in station_mags {
        let Some(mt) = sm.mag_type else {
            continue;
        };
        let idx = sm
            .mag_index
            .filter(|&k| k < magnitudes.len())
            .or_else(|| magnitudes.iter().position(|m| m.mag_type == mt));
        if let Some(k) = idx {
            let m = &mut magnitudes[k];
            m.station_magnitudes.push(StationMagnitude {
                station: sm.station,
                channel: sm.channel,
                mag_type: mt,
                value: sm.value,
                amplitude: sm.amplitude,
                period: sm.period,
                distance_km: sm.distance_km,
                used: sm.used,
            });
        }
    }

    // Pick preferred origin (else the first origin).
    let origin = preferred_origin_id
        .as_deref()
        .and_then(|pref| {
            origins
                .iter()
                .position(|(oid, _)| oid == pref)
                .map(|i| origins.remove(i).1)
        })
        .or_else(|| {
            if origins.is_empty() {
                None
            } else {
                Some(origins.remove(0).1)
            }
        });

    Ok(AutoEvent {
        id: event_id.clone(),
        status,
        revision,
        created_at,
        updated_at,
        event: Event {
            id: event_id,
            picks,
            origin,
            magnitudes,
            cmt: None,
            comment,
            detection: None,
        },
        revisions,
    })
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
            source: PickSource::Ml("PhaseNet".into()),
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
            source: PickSource::Ml("PhaseNet".into()),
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
            depth_fixed: false,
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

    #[test]
    fn refuses_non_monitor_or_broken_xml() {
        assert!(parse_auto_event_xml("<q:quakeml></q:quakeml>").is_err());
        assert!(parse_auto_event_xml("<q:quakeml><unclosed>").is_err());
        let bad = auto_event_xml(&sample_event()).replace("status=\"final\"", "status=\"weird\"");
        assert!(parse_auto_event_xml(&bad).is_err());
    }
}
