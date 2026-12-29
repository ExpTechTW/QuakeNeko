//! The form of a simulation filled in from an event.

use qn_core::event::MWW_HEADLINE_MIN_STATIONS;
use qn_core::{
    CmtSolution, Event, FocalPlane, Hypocenter, MOMENT_HEADLINE_MIN_STATIONS, MagType, Magnitude,
};
use qn_pipeline::magnitude::{MagnitudeQualifier, headline_magnitude, magnitude_flags};
use qn_tsunami::Request;
use qn_tsunami::setup::{Entry, Giver, SourceRequest};

use crate::event::Reference;

/// The event has neither a location nor a catalogue entry.
pub(crate) const NO_LOCATION: &str = "no_location";
/// No automatic event has this id.
pub(crate) const UNKNOWN_EVENT: &str = "unknown_event";

/// From this magnitude on the W phase is the better mechanism.
const W_PHASE_FROM: f64 = 7.0;

/// The request of `event`; `measured` is what is known against its magnitudes.
/// Without a location the event's catalogue entry stands in for it.
pub(crate) fn request_of(
    event: &Event,
    measured: &[MagnitudeQualifier],
    reference: Option<&Reference>,
) -> Result<Request, String> {
    let place = reference.map(|r| r.place.trim()).filter(|p| !p.is_empty());
    let mut source = SourceRequest {
        name: place.map(|place| Entry {
            value: place.to_string(),
            from: Giver::Hypocentre,
        }),
        ..SourceRequest::default()
    };
    let located = event.origin.as_ref();
    match (located, reference) {
        (Some(origin), _) => {
            let held = origin.depth_fixed || origin.depth_source.is_held();
            let depth = if held {
                Giver::HeldDepth
            } else {
                Giver::Hypocentre
            };
            let h = &origin.hypo;
            source.time = given(h.time, Giver::Hypocentre);
            source.lat = given(h.lat, Giver::Hypocentre);
            source.lon = given(h.lon, Giver::Hypocentre);
            source.depth_km = given(h.depth_km, depth);
        }
        (None, Some(r)) => {
            source.time = given(r.time, Giver::Hypocentre);
            source.lat = given(r.lat, Giver::Hypocentre);
            source.lon = given(r.lon, Giver::Hypocentre);
            source.depth_km = r.depth_km.and_then(|d| given(d, Giver::Hypocentre));
        }
        (None, None) => return Err(NO_LOCATION.into()),
    }
    if source.lat.is_none() || source.lon.is_none() {
        return Err(NO_LOCATION.into());
    }

    if let Some((tensor, giver, scale)) = mechanism(event) {
        let FocalPlane { strike, dip, rake } = tensor.plane1;
        source.strike = given(strike, giver);
        source.dip = given(dip, giver);
        source.rake = given(rake, giver);
        let other = tensor.plane2;
        source.other_plane = Some([other.strike, other.dip, other.rake]);
        source.mw = given(tensor.mw, giver);
        source.mag_type = Some(scale.to_string());
    } else if let Some(mag) = magnitude(event, located.map(|o| &o.hypo), measured) {
        source.mw = given(mag.value, Giver::Magnitude);
        source.mag_type = Some(mag.mag_type.to_string());
    } else if let Some(value) = reference.and_then(|r| r.magnitude) {
        source.mw = given(value, Giver::Magnitude);
        source.mag_type = reference.and_then(|r| r.mag_type.clone());
    }
    Ok(Request {
        source,
        ..Request::default()
    })
}

fn given(value: f64, from: Giver) -> Option<Entry<f64>> {
    value.is_finite().then_some(Entry { value, from })
}

/// The moment tensor to use: the W phase of a large event or of good quality,
/// else the regional one, else the W phase as it is.
fn mechanism(event: &Event) -> Option<(&CmtSolution, Giver, MagType)> {
    let sound = |t: &&CmtSolution| {
        let FocalPlane { strike, dip, rake } = t.plane1;
        [t.mw, strike, dip, rake].iter().all(|v| v.is_finite())
    };
    let regional = event
        .cmt
        .as_ref()
        .filter(sound)
        .map(|t| (t, Giver::Cmt, MagType::MwStar));
    let w_phase = event
        .wphase
        .as_ref()
        .filter(sound)
        .map(|t| (t, Giver::WPhase, MagType::Mww));
    match w_phase {
        Some((t, ..)) if t.mw >= W_PHASE_FROM || t.quality == 'A' => w_phase,
        _ => regional.or(w_phase),
    }
}

/// The magnitude nearest to a moment magnitude: the first of the moment scales
/// that nothing is known against, else the headline of the event.
fn magnitude<'a>(
    event: &'a Event,
    hypocentre: Option<&Hypocenter>,
    measured: &[MagnitudeQualifier],
) -> Option<&'a Magnitude> {
    const MOMENT: [(MagType, usize); 5] = [
        (MagType::Mww, MWW_HEADLINE_MIN_STATIONS),
        (MagType::MwStar, 0),
        (MagType::Mwpd, MOMENT_HEADLINE_MIN_STATIONS),
        (MagType::Mwp, MOMENT_HEADLINE_MIN_STATIONS),
        (MagType::Mw, 0),
    ];
    let sound = |m: &&Magnitude| {
        let flags = magnitude_flags(m, hypocentre, measured);
        !flags.lower_bound && !flags.out_of_region && !flags.is_inaccurate()
    };
    MOMENT
        .iter()
        .find_map(|&(scale, stations)| {
            event
                .magnitudes
                .iter()
                .find(|m| m.mag_type == scale && m.value.is_finite())
                .filter(|m| m.n_used() >= stations)
                .filter(sound)
        })
        .or_else(|| headline_magnitude(&event.magnitudes, hypocentre, measured))
}

#[cfg(test)]
mod tests {
    use qn_core::{DepthSource, Origin, StationId, StationMagnitude};

    use super::*;

    fn origin(depth_source: DepthSource) -> Origin {
        Origin {
            hypo: Hypocenter {
                time: 1.7e9,
                lat: 23.9,
                lon: 121.8,
                depth_km: 17.0,
            },
            rms: 0.2,
            erh_km: 1.0,
            erz_km: 2.0,
            gap_deg: 90.0,
            dmin_km: 10.0,
            quality: 'B',
            quality_fit: 'B',
            quality_geometry: 'B',
            n_stations: 12,
            n_p: 12,
            n_s: 8,
            iterations: 5,
            converged: true,
            depth_fixed: depth_source.is_held(),
            depth_source,
            arrivals: Vec::new(),
            velocity_model: "test".into(),
            method: "test".into(),
        }
    }

    fn mag(mag_type: MagType, value: f64, stations: usize) -> Magnitude {
        let station = StationMagnitude {
            station: StationId::new("TW", "NACB"),
            channel: "HHZ".into(),
            mag_type,
            value,
            amplitude: 1.0,
            period: None,
            distance_km: 100.0,
            used: true,
        };
        Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: vec![station; stations],
        }
    }

    fn tensor(mw: f64, quality: char, strike: f64) -> CmtSolution {
        CmtSolution {
            lat: 24.0,
            lon: 122.0,
            depth_km: 20.0,
            shift_s: 5.0,
            mt: [0.0; 6],
            m0: 1e20,
            mw,
            dc: 0.9,
            plane1: FocalPlane {
                strike,
                dip: 30.0,
                rake: 80.0,
            },
            plane2: FocalPlane {
                strike: 45.0,
                dip: 61.0,
                rake: 96.0,
            },
            vr: 0.8,
            n_sta: 8,
            n_comp: 20,
            gap_deg: 80.0,
            band_lo: 0.01,
            band_hi: 0.03,
            quality,
            fits: Vec::new(),
        }
    }

    fn event(magnitudes: Vec<Magnitude>) -> Event {
        Event {
            id: "e".into(),
            origin: Some(origin(DepthSource::Free)),
            magnitudes,
            ..Event::default()
        }
    }

    fn reference() -> Reference {
        Reference {
            catalog_id: "us1".into(),
            time: 1.6e9,
            lat: 38.3,
            lon: 142.4,
            depth_km: Some(29.0),
            magnitude: Some(9.1),
            mag_type: Some("mww".into()),
            place: "near the east coast of Honshu, Japan".into(),
        }
    }

    fn source(event: &Event) -> SourceRequest {
        request_of(event, &[], None).unwrap().source
    }

    #[test]
    fn a_located_event_gives_its_hypocentre_and_headline() {
        let s = source(&event(vec![mag(MagType::ML, 6.4, 20)]));
        let hypocentre = |value| {
            Some(Entry {
                value,
                from: Giver::Hypocentre,
            })
        };
        assert_eq!(s.time, hypocentre(1.7e9));
        assert_eq!((s.lat, s.lon), (hypocentre(23.9), hypocentre(121.8)));
        assert_eq!(s.depth_km, hypocentre(17.0));
        assert_eq!(
            s.mw,
            Some(Entry {
                value: 6.4,
                from: Giver::Magnitude
            })
        );
        assert_eq!(s.mag_type.as_deref(), Some("ML"));
        // What the event does not know stays blank.
        assert_eq!((s.strike, s.dip, s.rake), (None, None, None));
        assert_eq!((s.other_plane, s.name), (None, None));
    }

    #[test]
    fn a_held_depth_says_so() {
        for held in [
            DepthSource::SeismicityPrior,
            DepthSource::Conventional,
            DepthSource::User,
        ] {
            let mut e = event(Vec::new());
            e.origin = Some(origin(held));
            assert_eq!(source(&e).depth_km.unwrap().from, Giver::HeldDepth);
        }
        let mut e = event(Vec::new());
        e.origin = Some(origin(DepthSource::DepthPhases));
        assert_eq!(source(&e).depth_km.unwrap().from, Giver::Hypocentre);
        assert_eq!((source(&e).mw, source(&e).mag_type), (None, None));
    }

    /// The moment scales lead although the headline of a local event is its ML.
    #[test]
    fn a_moment_magnitude_is_taken_before_the_headline() {
        let take = |list: Vec<Magnitude>| {
            let s = source(&event(list));
            (s.mag_type.unwrap(), s.mw.unwrap().value)
        };
        let ml = || mag(MagType::ML, 6.9, 20);
        assert_eq!(
            take(vec![
                ml(),
                mag(MagType::Mwp, 7.0, 9),
                mag(MagType::Mww, 7.2, 9)
            ]),
            ("Mww".into(), 7.2)
        );
        assert_eq!(
            take(vec![ml(), mag(MagType::MwStar, 6.7, 5)]),
            ("Mw*".into(), 6.7)
        );
        // Too few stations.
        assert_eq!(
            take(vec![ml(), mag(MagType::Mww, 7.2, 2)]),
            ("ML".into(), 6.9)
        );
        assert_eq!(
            take(vec![ml(), mag(MagType::Mww, f64::NAN, 9)]),
            ("ML".into(), 6.9)
        );
    }

    #[test]
    fn a_magnitude_known_to_be_too_low_is_not_taken_for_mw() {
        use qn_pipeline::magnitude::BoundReason;
        let e = event(vec![mag(MagType::ML, 6.0, 20), mag(MagType::Mw, 5.6, 20)]);
        let reasons = BoundReason::CornerBelowBand;
        let measured = [MagnitudeQualifier::new(MagType::Mw, Some(reasons), false)];
        let s = request_of(&e, &measured, None).unwrap().source;
        assert_eq!(s.mag_type.as_deref(), Some("ML"));
        assert_eq!(source(&e).mag_type.as_deref(), Some("Mw"));
    }

    #[test]
    fn the_tensor_gives_both_planes_and_its_own_magnitude() {
        let mut e = event(vec![mag(MagType::ML, 6.9, 20)]);
        e.cmt = Some(tensor(6.6, 'B', 200.0));
        let s = source(&e);
        let cmt = |value| {
            Some(Entry {
                value,
                from: Giver::Cmt,
            })
        };
        assert_eq!(
            (s.strike, s.dip, s.rake),
            (cmt(200.0), cmt(30.0), cmt(80.0))
        );
        assert_eq!(s.other_plane, Some([45.0, 61.0, 96.0]));
        assert_eq!(s.mw, cmt(6.6));
        assert_eq!(s.mag_type.as_deref(), Some("Mw*"));
        // The place stays that of the location, not of the centroid.
        assert_eq!(s.lat.unwrap().value, 23.9);
    }

    #[test]
    fn the_w_phase_leads_when_the_event_is_large_or_the_solution_good() {
        let giver = |regional: Option<CmtSolution>, w_phase: CmtSolution| {
            let mut e = event(Vec::new());
            e.cmt = regional;
            e.wphase = Some(w_phase);
            let s = source(&e);
            (s.strike.unwrap().from, s.mag_type.unwrap())
        };
        let regional = || Some(tensor(6.6, 'A', 200.0));
        let w_phase = (Giver::WPhase, "Mww".to_string());
        assert_eq!(giver(regional(), tensor(7.1, 'B', 10.0)), w_phase);
        assert_eq!(giver(regional(), tensor(6.6, 'A', 10.0)), w_phase);
        assert_eq!(giver(None, tensor(6.6, 'B', 10.0)), w_phase);
        assert_eq!(
            giver(regional(), tensor(6.6, 'B', 10.0)),
            (Giver::Cmt, "Mw*".to_string())
        );
        let broken = tensor(7.5, 'A', f64::NAN);
        assert_eq!(giver(regional(), broken).0, Giver::Cmt);
    }

    #[test]
    fn a_catalogue_entry_stands_in_for_a_location() {
        let s = request_of(&Event::default(), &[], Some(&reference()))
            .unwrap()
            .source;
        assert_eq!(
            s.name,
            Some(Entry {
                value: "near the east coast of Honshu, Japan".into(),
                from: Giver::Hypocentre
            })
        );
        assert_eq!((s.lat.unwrap().value, s.lon.unwrap().value), (38.3, 142.4));
        assert_eq!(s.depth_km.unwrap().value, 29.0);
        assert_eq!(s.mw.unwrap().value, 9.1);
        assert_eq!(s.mag_type.as_deref(), Some("mww"));
        // An own location is newer than the catalogue.
        let own = request_of(&event(Vec::new()), &[], Some(&reference())).unwrap();
        assert_eq!(own.source.lat.unwrap().value, 23.9);
        assert_eq!(own.source.mw.unwrap().value, 9.1);
    }

    #[test]
    fn an_event_without_a_place_is_refused() {
        let refused = request_of(&Event::default(), &[], None);
        assert_eq!(refused, Err(NO_LOCATION.to_string()));
    }

    #[test]
    fn a_prefill_is_read_from_the_interface() {
        use crate::tsunami::TsunamiPrefill;
        let read = |text| serde_json::from_str::<TsunamiPrefill>(text).unwrap();
        assert_eq!(read(r#"{"kind":"open"}"#), TsunamiPrefill::Open);
        assert_eq!(
            read(r#"{"kind":"auto","id":"20251229T010203"}"#),
            TsunamiPrefill::Auto {
                id: "20251229T010203".into()
            }
        );
    }
}
