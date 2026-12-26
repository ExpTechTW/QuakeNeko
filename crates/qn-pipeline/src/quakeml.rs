//! A basic QuakeML 1.2 (BED) writer: events with their picks, origin and
//! arrivals, and magnitudes with station magnitudes.
//!
//! Units follow QuakeML: depths and horizontal uncertainties in metres,
//! arrival distances in degrees, times as ISO 8601 UTC with microseconds.
//! Values QuakeNeko does not know (NaN) are left out. Resource identifiers
//! are `smi:local/quakeneko/<event id>/…` (the event's position in the list
//! when it has no id). Picks made by hand are `manual`, others `automatic`;
//! an origin is `manual` when any of its picks is. A magnitude that is a
//! lower bound or outside its calibration region
//! ([`quakeml_qualified`]) keeps its value and gets a comment saying so.
//! `preferredMagnitudeID` names the headline magnitude
//! ([`crate::magnitude::headline_magnitude`], with those flags).
//!
//! Moment tensors are `focalMechanism`s with a `momentTensor` each: the
//! regional CMT (Mw*) and the W-phase solution (Mww), both automatic, their
//! `momentMagnitudeID` naming their magnitude; the tensor in
//! `[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]`, N·m.

use std::fmt::Write as _;

use qn_core::{
    CmtSolution, DepthSource, Epoch, Event, MagType, Nslc, Onset, Origin, PickSource, Polarity,
    geo, time,
};
use qn_magnitude::MagnitudeQualifier;

/// QuakeML's `depthType` of `o`: `operator assigned` for a held depth
/// (`depth_fixed`, whatever held it), `constrained by depth phases` for
/// [`DepthSource::DepthPhases`], `from location` otherwise.
pub(crate) fn depth_type(o: &Origin) -> &'static str {
    if o.depth_fixed {
        "operator assigned"
    } else if o.depth_source == DepthSource::DepthPhases {
        "constrained by depth phases"
    } else {
        "from location"
    }
}

/// The origin comment saying what held a depth (`depthType` alone says only
/// `operator assigned`); `None` for a solved depth.
fn depth_source_comment(source: DepthSource) -> Option<&'static str> {
    match source {
        DepthSource::Free | DepthSource::DepthPhases => None,
        DepthSource::SeismicityPrior => Some(
            "depth source: seismicity_prior (held at the median depth of past earthquakes in the region, ISC default-depth method)",
        ),
        DepthSource::Conventional => {
            Some("depth source: conventional (held at the conventional 33 km)")
        }
        DepthSource::User => Some("depth source: user (held where the user fixed it)"),
    }
}

/// `s` escaped for XML text and attributes (control characters other than
/// tab and line breaks dropped).
pub(crate) fn esc(s: &str) -> String {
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

/// A resource-identifier-safe form of `s`.
pub(crate) fn rid(s: &str) -> String {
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

/// ISO 8601 UTC rounded to the microsecond.
fn iso(t: Epoch) -> String {
    let us = (t * 1e6).round() as i64;
    let (s, f) = (us.div_euclid(1_000_000), us.rem_euclid(1_000_000));
    format!("{}.{f:06}Z", time::format(s as f64, "%Y-%m-%dT%H:%M:%S"))
}

/// A QuakeML quantity element (`value`, and `uncertainty` when finite and
/// non-negative); nothing for a non-finite value.
pub(crate) fn quantity(out: &mut String, indent: &str, name: &str, value: f64, unc: Option<f64>) {
    if !value.is_finite() {
        return;
    }
    let _ = write!(out, "{indent}<{name}><value>{value}</value>");
    if let Some(u) = unc.filter(|u| u.is_finite() && *u >= 0.0) {
        let _ = write!(out, "<uncertainty>{u}</uncertainty>");
    }
    let _ = writeln!(out, "</{name}>");
}

/// An element holding `value`, escaped.
pub(crate) fn simple(out: &mut String, indent: &str, name: &str, value: impl std::fmt::Display) {
    let _ = writeln!(out, "{indent}<{name}>{}</{name}>", esc(&value.to_string()));
}

fn waveform_id(n: &Nslc) -> String {
    format!(
        "<waveformID networkCode=\"{}\" stationCode=\"{}\" locationCode=\"{}\" channelCode=\"{}\"/>",
        esc(&n.net),
        esc(&n.sta),
        esc(&n.loc),
        esc(&n.cha)
    )
}

/// QuakeML's name of a magnitude type.
pub(crate) fn mag_type(t: MagType) -> &'static str {
    match t {
        MagType::ML => "ML",
        MagType::MlStar => "ML*",
        MagType::Md => "Md",
        MagType::Mw => "Mw",
        MagType::MwStar => "Mw*",
        MagType::Mpd => "Mpd",
        MagType::Mj => "Mj",
        MagType::Mb => "mb",
        MagType::MbBb => "mB_BB",
        MagType::Ms20 => "Ms_20",
        MagType::MsBb => "Ms_BB",
        MagType::Mwp => "Mwp",
        MagType::Mwpd => "Mwpd",
        MagType::Mww => "Mww",
    }
}

/// The comment of a flagged magnitude: `lower bound (spectral_saturation)`,
/// `outside the calibration region` (Mw\*: `outside the region of its Earth
/// model`), `deeper than the formula's 60 km`
/// (Mj), `possibly inaccurate (scatter, few_stations)`, joined by `; `.
fn qualifier_comment(q: &MagnitudeQualifier) -> Option<String> {
    let mut parts = Vec::new();
    if q.lower_bound {
        parts.push(match q.bound_reason {
            Some(r) => format!("lower bound ({})", r.code()),
            None => "lower bound".to_string(),
        });
    }
    if q.out_of_region {
        let of = if q.mag_type == MagType::MwStar.to_string() {
            "region of its Earth model"
        } else {
            "calibration region"
        };
        parts.push(format!("outside the {of}"));
    }
    if q.deep_source {
        parts.push(format!(
            "deeper than the formula's {:.0} km",
            qn_magnitude::MJ_MAX_DEPTH_KM
        ));
    }
    if !q.warnings.is_empty() {
        let codes: Vec<&str> = q.warnings.iter().map(|w| w.code()).collect();
        parts.push(format!("possibly inaccurate ({})", codes.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn write_event(out: &mut String, e: &Event, n: usize, qualifiers: &[MagnitudeQualifier]) {
    let id = if e.id.trim().is_empty() {
        format!("event-{n}")
    } else {
        rid(e.id.trim())
    };
    let base = format!("smi:local/quakeneko/{id}");
    let i1 = "    ";
    let i2 = "      ";
    let i3 = "        ";
    let _ = writeln!(out, "  <event publicID=\"{base}\">");
    if e.origin.is_some() {
        simple(out, i1, "preferredOriginID", format!("{base}/origin"));
    }
    if let Some(m) = crate::magnitude::event_headline(e, qualifiers)
        && let Some(k) = e.magnitudes.iter().position(|x| std::ptr::eq(x, m))
    {
        simple(
            out,
            i1,
            "preferredMagnitudeID",
            format!("{base}/magnitude/{k}"),
        );
    }
    simple(out, i1, "type", "earthquake");
    if !e.comment.trim().is_empty() {
        let _ = writeln!(
            out,
            "{i1}<comment><text>{}</text></comment>",
            esc(e.comment.trim())
        );
    }
    for (k, p) in e.picks.iter().enumerate() {
        if !p.time.is_finite() {
            continue;
        }
        let _ = writeln!(out, "{i1}<pick publicID=\"{base}/pick/{k}\">");
        let unc = (p.uncertainty.is_finite() && p.uncertainty > 0.0).then_some(p.uncertainty);
        let _ = write!(out, "{i2}<time><value>{}</value>", iso(p.time));
        if let Some(u) = unc {
            let _ = write!(out, "<uncertainty>{u}</uncertainty>");
        }
        let _ = writeln!(out, "</time>");
        let _ = writeln!(out, "{i2}{}", waveform_id(&p.nslc));
        let onset = match p.onset {
            Onset::Impulsive => "impulsive",
            Onset::Emergent => "emergent",
            Onset::Questionable => "questionable",
        };
        simple(out, i2, "onset", onset);
        simple(out, i2, "phaseHint", p.phase);
        match p.polarity {
            Polarity::Up => simple(out, i2, "polarity", "positive"),
            Polarity::Down => simple(out, i2, "polarity", "negative"),
            Polarity::Unknown => {}
        }
        // Every automatic pick names the automatic picker, not its model.
        let (mode, method) = match &p.source {
            PickSource::Manual => ("manual", None),
            PickSource::Ml(_) => ("automatic", Some("auto_picker")),
        };
        if let Some(m) = method {
            simple(
                out,
                i2,
                "methodID",
                format!("smi:local/quakeneko/method/{m}"),
            );
        }
        simple(out, i2, "evaluationMode", mode);
        let _ = writeln!(out, "{i1}</pick>");
    }
    if let Some(o) = &e.origin {
        let h = &o.hypo;
        let _ = writeln!(out, "{i1}<origin publicID=\"{base}/origin\">");
        if h.time.is_finite() {
            let _ = writeln!(out, "{i2}<time><value>{}</value></time>", iso(h.time));
        }
        let km_deg = geo::KM_PER_DEG;
        quantity(out, i2, "latitude", h.lat, None);
        quantity(out, i2, "longitude", h.lon, None);
        quantity(
            out,
            i2,
            "depth",
            h.depth_km * 1000.0,
            Some(o.erz_km * 1000.0),
        );
        simple(out, i2, "depthType", depth_type(o));
        simple(
            out,
            i2,
            "methodID",
            "smi:local/quakeneko/method/hypo71_geiger",
        );
        if !o.velocity_model.is_empty() {
            simple(
                out,
                i2,
                "earthModelID",
                format!("smi:local/quakeneko/model/{}", rid(&o.velocity_model)),
            );
        }
        let _ = writeln!(out, "{i2}<quality>");
        simple(out, i3, "associatedPhaseCount", o.arrivals.len());
        simple(out, i3, "usedPhaseCount", o.n_phases());
        simple(out, i3, "usedStationCount", o.n_stations);
        if o.rms.is_finite() {
            simple(out, i3, "standardError", o.rms);
        }
        if o.gap_deg.is_finite() {
            simple(out, i3, "azimuthalGap", o.gap_deg);
        }
        if o.dmin_km.is_finite() {
            simple(out, i3, "minimumDistance", o.dmin_km / km_deg);
        }
        let _ = writeln!(out, "{i2}</quality>");
        if o.erh_km.is_finite() {
            let _ = writeln!(
                out,
                "{i2}<originUncertainty><horizontalUncertainty>{}</horizontalUncertainty><preferredDescription>horizontal uncertainty</preferredDescription></originUncertainty>",
                o.erh_km * 1000.0
            );
        }
        let manual = e.picks.iter().any(|p| p.source == PickSource::Manual);
        simple(
            out,
            i2,
            "evaluationMode",
            if manual { "manual" } else { "automatic" },
        );
        if let Some(text) = depth_source_comment(o.depth_source) {
            let _ = writeln!(out, "{i2}<comment><text>{text}</text></comment>");
        }
        for (k, a) in o.arrivals.iter().enumerate() {
            if a.pick_index >= e.picks.len() || !e.picks[a.pick_index].time.is_finite() {
                continue;
            }
            let _ = writeln!(out, "{i2}<arrival publicID=\"{base}/arrival/{k}\">");
            simple(out, i3, "pickID", format!("{base}/pick/{}", a.pick_index));
            let ph = a.phase.unwrap_or(e.picks[a.pick_index].phase);
            simple(out, i3, "phase", ph);
            if a.azimuth.is_finite() {
                simple(out, i3, "azimuth", a.azimuth);
            }
            if a.distance_km.is_finite() {
                simple(out, i3, "distance", a.distance_km / km_deg);
            }
            quantity(out, i3, "takeoffAngle", a.takeoff, None);
            if a.residual.is_finite() {
                simple(out, i3, "timeResidual", a.residual);
            }
            simple(out, i3, "timeWeight", if a.used { a.weight } else { 0.0 });
            let _ = writeln!(out, "{i2}</arrival>");
        }
        let _ = writeln!(out, "{i1}</origin>");
    }
    for (k, m) in e.magnitudes.iter().enumerate() {
        if !m.value.is_finite() {
            continue;
        }
        let _ = writeln!(out, "{i1}<magnitude publicID=\"{base}/magnitude/{k}\">");
        quantity(out, i2, "mag", m.value, Some(m.uncertainty));
        simple(out, i2, "type", mag_type(m.mag_type));
        if e.origin.is_some() {
            simple(out, i2, "originID", format!("{base}/origin"));
        }
        simple(out, i2, "stationCount", m.n_used());
        let kind = m.mag_type.to_string();
        if let Some(text) = qualifiers
            .iter()
            .find(|q| q.mag_type == kind)
            .and_then(qualifier_comment)
        {
            let _ = writeln!(out, "{i2}<comment><text>{}</text></comment>", esc(&text));
        }
        let _ = writeln!(out, "{i1}</magnitude>");
    }
    for (k, m) in e.magnitudes.iter().enumerate() {
        for (j, sm) in m.station_magnitudes.iter().enumerate() {
            if !sm.value.is_finite() {
                continue;
            }
            let _ = writeln!(
                out,
                "{i1}<stationMagnitude publicID=\"{base}/magnitude/{k}/station/{j}\">"
            );
            if e.origin.is_some() {
                simple(out, i2, "originID", format!("{base}/origin"));
            }
            quantity(out, i2, "mag", sm.value, None);
            simple(out, i2, "type", mag_type(sm.mag_type));
            let _ = writeln!(
                out,
                "{i2}<waveformID networkCode=\"{}\" stationCode=\"{}\" channelCode=\"{}\"/>",
                esc(&sm.station.net),
                esc(&sm.station.sta),
                esc(&sm.channel)
            );
            let _ = writeln!(out, "{i1}</stationMagnitude>");
        }
    }
    let mechanisms = [
        (e.cmt.as_ref(), "cmt", MagType::MwStar),
        (e.wphase.as_ref(), "wphase", MagType::Mww),
    ];
    for (sol, name, kind) in mechanisms {
        if let Some(sol) = sol {
            let mag = e
                .magnitudes
                .iter()
                .position(|m| m.mag_type == kind && m.value.is_finite());
            write_mechanism(out, e, &base, name, sol, mag);
        }
    }
    let _ = writeln!(out, "  </event>");
}

/// A moment tensor `sol` as a `focalMechanism` named `name` (`cmt`, the
/// regional CMT; `wphase`, the W-phase inversion), its `momentTensor`
/// naming magnitude `mag` of the event.
fn write_mechanism(
    out: &mut String,
    e: &Event,
    base: &str,
    name: &str,
    sol: &CmtSolution,
    mag: Option<usize>,
) {
    let (i1, i2, i3, i4) = ("    ", "      ", "        ", "          ");
    let id = format!("{base}/focalmechanism/{name}");
    let _ = writeln!(out, "{i1}<focalMechanism publicID=\"{id}\">");
    if e.origin.is_some() {
        simple(out, i2, "triggeringOriginID", format!("{base}/origin"));
    }
    let _ = writeln!(out, "{i2}<nodalPlanes>");
    for (tag, p) in [("nodalPlane1", sol.plane1), ("nodalPlane2", sol.plane2)] {
        let _ = writeln!(out, "{i3}<{tag}>");
        quantity(out, i4, "strike", p.strike, None);
        quantity(out, i4, "dip", p.dip, None);
        quantity(out, i4, "rake", p.rake, None);
        let _ = writeln!(out, "{i3}</{tag}>");
    }
    let _ = writeln!(out, "{i2}</nodalPlanes>");
    if sol.gap_deg.is_finite() {
        simple(out, i2, "azimuthalGap", sol.gap_deg);
    }
    let misfit = (1.0 - sol.vr).max(0.0).sqrt();
    if misfit.is_finite() {
        simple(out, i2, "misfit", misfit);
    }
    simple(
        out,
        i2,
        "methodID",
        format!("smi:local/quakeneko/method/{name}"),
    );
    simple(out, i2, "evaluationMode", "automatic");
    let _ = writeln!(out, "{i2}<momentTensor publicID=\"{id}/momenttensor\">");
    simple(out, i3, "derivedOriginID", format!("{base}/origin"));
    if let Some(k) = mag {
        simple(
            out,
            i3,
            "momentMagnitudeID",
            format!("{base}/magnitude/{k}"),
        );
    }
    quantity(out, i3, "scalarMoment", sol.m0, None);
    let rtp = qn_magnitude::wphase::ned_to_rtp(sol.mt);
    let _ = writeln!(out, "{i3}<tensor>");
    for (tag, v) in ["Mrr", "Mtt", "Mpp", "Mrt", "Mrp", "Mtp"].iter().zip(rtp) {
        quantity(out, i4, tag, v, None);
    }
    let _ = writeln!(out, "{i3}</tensor>");
    if sol.vr.is_finite() {
        simple(out, i3, "varianceReduction", sol.vr);
    }
    if sol.dc.is_finite() {
        simple(out, i3, "doubleCouple", sol.dc);
    }
    let _ = writeln!(out, "{i3}<dataUsed>");
    simple(
        out,
        i4,
        "waveType",
        if name == "wphase" {
            "body waves"
        } else {
            "combined"
        },
    );
    simple(out, i4, "stationCount", sol.n_sta);
    simple(out, i4, "componentCount", sol.n_comp);
    if sol.band_hi.is_finite() && sol.band_hi > 0.0 {
        simple(out, i4, "shortestPeriod", 1.0 / sol.band_hi);
    }
    if sol.band_lo.is_finite() && sol.band_lo > 0.0 {
        simple(out, i4, "longestPeriod", 1.0 / sol.band_lo);
    }
    let _ = writeln!(out, "{i3}</dataUsed>");
    simple(
        out,
        i3,
        "methodID",
        format!("smi:local/quakeneko/method/{name}"),
    );
    simple(
        out,
        i3,
        "category",
        if name == "wphase" {
            "teleseismic"
        } else {
            "regional"
        },
    );
    simple(out, i3, "inversionType", "zero trace");
    let _ = writeln!(out, "{i2}</momentTensor>");
    let _ = writeln!(out, "{i1}</focalMechanism>");
}

/// The events as a QuakeML 1.2 document.
pub fn quakeml(events: &[Event]) -> String {
    let plain: Vec<(&Event, &[MagnitudeQualifier])> = events.iter().map(|e| (e, &[][..])).collect();
    quakeml_qualified(&plain)
}

/// [`quakeml`] with each event's magnitude flags: a flagged magnitude gets
/// a `<comment>` (`lower bound (pd_saturation)`, `outside the calibration
/// region`); its `<mag>` stays the number.
pub fn quakeml_qualified(events: &[(&Event, &[MagnitudeQualifier])]) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<q:quakeml xmlns:q=\"http://quakeml.org/xmlns/quakeml/1.2\" xmlns=\"http://quakeml.org/xmlns/bed/1.2\">\n");
    out.push_str(" <eventParameters publicID=\"smi:local/quakeneko/catalog\">\n");
    for (n, (e, qualifiers)) in events.iter().enumerate() {
        write_event(&mut out, e, n, qualifiers);
    }
    out.push_str(" </eventParameters>\n</q:quakeml>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{
        Arrival, Hypocenter, Magnitude, Origin, Phase, Pick, StationId, StationMagnitude,
    };

    /// Checks tags balance (a small well-formedness check) and returns the
    /// element names in document order.
    fn elements(xml: &str) -> Vec<String> {
        let mut stack: Vec<String> = Vec::new();
        let mut names = Vec::new();
        let mut rest = xml;
        while let Some(i) = rest.find('<') {
            rest = &rest[i + 1..];
            let j = rest.find('>').expect("unclosed tag");
            let tag = &rest[..j];
            rest = &rest[j + 1..];
            if tag.starts_with('?') {
                continue;
            }
            if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(stack.pop().as_deref(), Some(name), "mismatched </{name}>");
            } else {
                let name = tag
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .trim_end_matches('/')
                    .to_owned();
                names.push(name.clone());
                if !tag.ends_with('/') {
                    stack.push(name);
                }
            }
        }
        assert!(stack.is_empty(), "unclosed {stack:?}");
        names
    }

    fn event() -> Event {
        let n = Nslc::new("TW", "NACB", "", "HHZ");
        let mut p = Pick::manual(n.clone(), Phase::P, 1_790_620_850.912);
        p.polarity = Polarity::Up;
        let mut s = Pick::manual(
            Nslc::new("TW", "NACB", "", "HHN"),
            Phase::S,
            1_790_620_855.2,
        );
        s.source = PickSource::Ml("auto".into());
        s.onset = Onset::Emergent;
        let mut bad = p.clone();
        bad.time = f64::NAN;
        Event {
            id: "2026 09/28 <x>".into(),
            picks: vec![p, s, bad],
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: 1_790_620_845.234,
                    lat: 23.7438,
                    lon: 121.8059,
                    depth_km: 16.85,
                },
                rms: 0.19,
                erh_km: 0.6,
                erz_km: 0.77,
                gap_deg: 140.0,
                dmin_km: 25.4,
                n_p: 1,
                n_s: 1,
                n_stations: 1,
                arrivals: vec![
                    Arrival {
                        pick_index: 0,
                        nslc: n,
                        phase: Some(Phase::P),
                        distance_km: 111.19492664455873,
                        azimuth: 270.0,
                        takeoff: f64::NAN,
                        travel_time: 5.0,
                        residual: -0.12,
                        weight: 0.9,
                        used: true,
                    },
                    Arrival {
                        pick_index: 7,
                        ..Default::default()
                    },
                ],
                velocity_model: "Taiwan H14 1-D".into(),
                ..Default::default()
            }),
            magnitudes: vec![Magnitude {
                mag_type: MagType::ML,
                value: 5.2,
                uncertainty: 0.2,
                station_magnitudes: vec![StationMagnitude {
                    station: StationId::new("TW", "NACB"),
                    channel: "HH?".into(),
                    mag_type: MagType::ML,
                    value: 5.1,
                    amplitude: 12.0,
                    period: None,
                    distance_km: 25.4,
                    used: true,
                }],
            }],
            cmt: None,
            wphase: None,
            comment: "a & b".into(),
            detection: None,
        }
    }

    /// The document to the byte, as of 2026-12-15: the sample event, one
    /// without an id or origin, and one with NaNs, a manual pick and odd
    /// characters. 2026-12-19: automatic picks name the automatic picker
    /// (`method/auto_picker`); with the old `method/PhaseNet_ETHZ` in its
    /// place the hash is the one before, 0x7a69_a931_5514_3701.
    #[test]
    fn document_is_pinned() {
        let a = event();
        let mut b = event();
        b.id = String::new();
        b.origin = None;
        let mut c = event();
        c.comment = "a & b <c> \"d\" 'e'\u{1}".into();
        if let Some(o) = c.origin.as_mut() {
            o.erz_km = f64::NAN;
            o.gap_deg = f64::NAN;
        }
        if let Some(p) = c.picks.first_mut() {
            p.source = PickSource::Manual;
            p.uncertainty = f64::NAN;
        }
        let doc = quakeml(&[a, b, c]);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in doc.bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        assert_eq!(h, 0xa911_d854_fb59_924b, "{h:#018x}");
    }

    #[test]
    fn document_structure_and_values() {
        let x = quakeml(&[event(), Event::default()]);
        if let Ok(p) = std::env::var("QN_QUAKEML_OUT") {
            std::fs::write(p, &x).unwrap();
        }
        let names = elements(&x);
        assert_eq!(names[0], "q:quakeml");
        assert_eq!(names.iter().filter(|n| *n == "event").count(), 2);
        assert_eq!(
            names.iter().filter(|n| *n == "pick").count(),
            2,
            "NaN pick left out"
        );
        assert_eq!(
            names.iter().filter(|n| *n == "arrival").count(),
            1,
            "bad index left out"
        );
        assert!(x.contains("<event publicID=\"smi:local/quakeneko/2026_09_28__x_\">"));
        assert!(x.contains("<event publicID=\"smi:local/quakeneko/event-1\">"));
        assert!(x.contains(
            "<time><value>2026-09-28T18:40:50.912000Z</value><uncertainty>0.05</uncertainty></time>"
        ));
        assert!(x.contains("<waveformID networkCode=\"TW\" stationCode=\"NACB\" locationCode=\"\" channelCode=\"HHZ\"/>"));
        assert!(x.contains("<polarity>positive</polarity>"));
        assert!(x.contains("<evaluationMode>manual</evaluationMode>"));
        assert!(x.contains("<methodID>smi:local/quakeneko/method/auto_picker</methodID>"));
        assert!(x.contains("<depth><value>16850</value><uncertainty>770</uncertainty></depth>"));
        assert!(x.contains("<distance>1</distance>"), "km → degrees");
        assert!(x.contains("<minimumDistance>"));
        assert!(x.contains("<horizontalUncertainty>600</horizontalUncertainty>"));
        assert!(x.contains("<mag><value>5.2</value><uncertainty>0.2</uncertainty></mag>"));
        assert!(x.contains("<preferredMagnitudeID>smi:local/quakeneko/2026_09_28__x_/magnitude/0</preferredMagnitudeID>"));
        assert!(x.contains("<comment><text>a &amp; b</text></comment>"));
        assert!(!x.contains("takeoffAngle"), "NaN left out");
        assert!(x.contains("<stationMagnitude publicID="));
    }

    /// A flagged magnitude keeps its number and gets a comment; others are
    /// written as by [`quakeml`].
    #[test]
    fn flagged_magnitudes_get_a_comment() {
        use qn_magnitude::BoundReason;
        let e = event();
        let flags = [
            MagnitudeQualifier::new(MagType::ML, Some(BoundReason::MlSaturation), true),
            MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::SpectralSaturation), false),
        ];
        let x = quakeml_qualified(&[(&e, &flags[..])]);
        assert!(x.contains("<mag><value>5.2</value><uncertainty>0.2</uncertainty></mag>"));
        assert!(x.contains(
            "<stationCount>1</stationCount>\n      <comment><text>lower bound (ml_saturation); outside the calibration region</text></comment>\n    </magnitude>"
        ));
        assert_eq!(
            x.matches("<comment>").count(),
            2,
            "the event's and the ML's"
        );
        assert_eq!(
            quakeml_qualified(&[(&e, &[][..])]),
            quakeml(std::slice::from_ref(&e))
        );
        let region = MagnitudeQualifier::new(MagType::ML, None, true);
        assert_eq!(
            qualifier_comment(&region).as_deref(),
            Some("outside the calibration region")
        );
        assert_eq!(
            qualifier_comment(&MagnitudeQualifier::new(MagType::ML, None, false)),
            None
        );
        let deep_mj = MagnitudeQualifier {
            deep_source: true,
            ..MagnitudeQualifier::new(MagType::Mj, Some(BoundReason::MjSaturation), false)
        };
        assert_eq!(
            qualifier_comment(&deep_mj).as_deref(),
            Some("lower bound (mj_saturation); deeper than the formula's 60 km")
        );
        let warned = MagnitudeQualifier {
            warnings: vec![
                qn_magnitude::WarningReason::Scatter { sigma: 0.4, n: 40 },
                qn_magnitude::WarningReason::FewStations { n: 2 },
            ],
            ..MagnitudeQualifier::new(MagType::Mw, Some(BoundReason::CornerBelowBand), false)
        };
        assert_eq!(
            qualifier_comment(&warned).as_deref(),
            Some("lower bound (corner_below_band); possibly inaccurate (scatter, few_stations)")
        );
        assert_eq!(mag_type(MagType::Mj), "Mj");
        for (t, name) in [
            (MagType::Mb, "mb"),
            (MagType::MbBb, "mB_BB"),
            (MagType::Ms20, "Ms_20"),
            (MagType::MsBb, "Ms_BB"),
            (MagType::Mwp, "Mwp"),
            (MagType::Mwpd, "Mwpd"),
            (MagType::Mww, "Mww"),
        ] {
            assert_eq!(mag_type(t), name);
            assert_eq!(t.to_string(), name);
        }
    }

    /// `preferredMagnitudeID` names the headline: the Mwp of a large event
    /// without a local Mw; with the exports' flags, a lower-bound Mw gives
    /// way to it.
    #[test]
    fn the_preferred_magnitude_is_the_headline() {
        let counted = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: (0..n)
                .map(|i| qn_core::StationMagnitude {
                    station: qn_core::StationId::new("IU", &format!("S{i}")),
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
        let mut e = event();
        e.magnitudes = vec![
            counted(MagType::Mj, 7.51, 20),
            counted(MagType::Mwp, 7.15, 30),
            counted(MagType::Mwpd, 7.11, 30),
        ];
        let x = quakeml(std::slice::from_ref(&e));
        let id = "<preferredMagnitudeID>smi:local/quakeneko/2026_09_28__x_/magnitude/";
        assert!(x.contains(&format!("{id}1</preferredMagnitudeID>")), "{x}");
        e.magnitudes.insert(0, counted(MagType::Mw, 5.9, 6));
        let x = quakeml(std::slice::from_ref(&e));
        assert!(x.contains(&format!("{id}0</preferredMagnitudeID>")));
        let corner = MagnitudeQualifier::new(
            MagType::Mw,
            Some(qn_magnitude::BoundReason::CornerBelowBand),
            false,
        );
        let x = quakeml_qualified(&[(&e, std::slice::from_ref(&corner))]);
        assert!(x.contains(&format!("{id}2</preferredMagnitudeID>")));
    }

    /// A solution of the shape the W-phase inversion and the CMT give.
    fn solution(mw: f64) -> CmtSolution {
        CmtSolution {
            lat: 32.75,
            lon: 130.76,
            depth_km: 12.0,
            shift_s: 9.0,
            // [Mnn, Mee, Mdd, Mne, Mnd, Med]
            mt: [1.0e18, -2.0e18, 1.0e18, 3.0e18, -4.0e18, 5.0e18],
            m0: 1.9e19,
            mw,
            dc: 0.87,
            plane1: qn_core::FocalPlane {
                strike: 226.0,
                dip: 84.0,
                rake: -142.0,
            },
            plane2: qn_core::FocalPlane {
                strike: 132.0,
                dip: 52.0,
                rake: -7.0,
            },
            vr: 0.91,
            n_sta: 21,
            n_comp: 21,
            gap_deg: 48.0,
            band_lo: 0.001,
            band_hi: 0.005,
            quality: 'A',
            fits: Vec::new(),
        }
    }

    /// The W-phase solution is a magnitude of type Mww and a focal
    /// mechanism whose moment tensor names it, the tensor in Mrr … Mtp; the
    /// CMT is one too, naming its Mw*. Mww heads Mj as the preferred
    /// magnitude.
    #[test]
    fn moment_tensors_are_focal_mechanisms() {
        let mut e = event();
        let mww = Magnitude {
            mag_type: MagType::Mww,
            value: 6.76,
            uncertainty: f64::NAN,
            station_magnitudes: (0..21)
                .map(|i| qn_core::StationMagnitude {
                    station: qn_core::StationId::new("IU", &format!("S{i}")),
                    channel: "BHZ".into(),
                    mag_type: MagType::Mww,
                    value: 6.76,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 5_000.0,
                    used: true,
                })
                .collect(),
        };
        e.magnitudes = vec![
            Magnitude {
                mag_type: MagType::Mj,
                value: 6.82,
                uncertainty: f64::NAN,
                station_magnitudes: Vec::new(),
            },
            mww,
        ];
        e.wphase = Some(solution(6.76));
        let x = quakeml(std::slice::from_ref(&e));
        let names = elements(&x);
        assert_eq!(names.iter().filter(|n| *n == "focalMechanism").count(), 1);
        let base = "smi:local/quakeneko/2026_09_28__x_";
        assert!(x.contains("<type>Mww</type>"));
        assert!(x.contains(&format!(
            "<focalMechanism publicID=\"{base}/focalmechanism/wphase\">"
        )));
        assert!(x.contains(&format!(
            "<momentMagnitudeID>{base}/magnitude/1</momentMagnitudeID>"
        )));
        // Mrr = Mdd, Mtt = Mnn, Mpp = Mee, Mrt = Mnd, Mrp = −Med, Mtp = −Mne.
        for (tag, v) in [
            ("Mrr", "1000000000000000000"),
            ("Mtt", "1000000000000000000"),
            ("Mpp", "-2000000000000000000"),
            ("Mrt", "-4000000000000000000"),
            ("Mrp", "-5000000000000000000"),
            ("Mtp", "-3000000000000000000"),
        ] {
            assert!(
                x.contains(&format!("<{tag}><value>{v}</value></{tag}>")),
                "{tag}"
            );
        }
        assert!(x.contains("<strike><value>226</value></strike>"));
        assert!(x.contains("<varianceReduction>0.91</varianceReduction>"));
        assert!(x.contains("<doubleCouple>0.87</doubleCouple>"));
        assert!(x.contains("<stationCount>21</stationCount>"));
        assert!(x.contains("<shortestPeriod>200</shortestPeriod>"));
        assert!(x.contains("<longestPeriod>1000</longestPeriod>"));
        assert!(x.contains("<category>teleseismic</category>"));
        assert!(x.contains(&format!(
            "<preferredMagnitudeID>{base}/magnitude/1</preferredMagnitudeID>"
        )));
        e.magnitudes.push(Magnitude {
            mag_type: MagType::MwStar,
            value: 6.2,
            uncertainty: f64::NAN,
            station_magnitudes: Vec::new(),
        });
        e.cmt = Some(solution(6.2));
        let x = quakeml(std::slice::from_ref(&e));
        assert_eq!(
            elements(&x).iter().filter(|n| *n == "momentTensor").count(),
            2
        );
        assert!(x.contains(&format!(
            "<momentMagnitudeID>{base}/magnitude/2</momentMagnitudeID>"
        )));
        assert!(x.contains("<category>regional</category>"));
    }

    #[test]
    fn escaping_and_ids() {
        assert_eq!(iso(1.9999996), "1970-01-01T00:00:02.000000Z");
        assert_eq!(iso(-0.5), "1969-12-31T23:59:59.500000Z");
        assert_eq!(
            esc("<a href='x'>&\"\u{1}"),
            "&lt;a href=&apos;x&apos;&gt;&amp;&quot;"
        );
        assert_eq!(rid("a b/c:d"), "a_b_c_d");
        let x = quakeml(&[]);
        assert_eq!(elements(&x), ["q:quakeml", "eventParameters"]);
    }
}
