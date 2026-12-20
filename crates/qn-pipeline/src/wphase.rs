//! The W-phase moment magnitude Mww of a located event
//! ([`qn_magnitude::wphase`]) fed from the pipeline's types: one vertical
//! broadband channel per station 5°–90° away, its P from the station's
//! first P pick or the magnitudes' travel times, its response and
//! orientation from the station's channel at the origin time.
//!
//! The W window of a station `Δ` degrees away ends 15 s/° × Δ after its P,
//! about 25 minutes after the origin at 90°. A fresh event
//! ([`measure_wphase`]: some station's window not yet recorded at `now`)
//! measures from the stations within [`STAGED_MAX_DEG`] first, and says
//! when the records for the full set will exist ([`WphaseRun::rerun_at`]);
//! an event whose records all exist uses every station at once.
//!
//! The Green's functions come from a [`GreensProvider`] (the engine's reads
//! IRIS Syngine through a cache); none is fetched here.

use std::collections::BTreeMap;

use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{
    CmtSolution, Epoch, Event, MagType, Magnitude, Nslc, Phase, Station, StationId,
    StationMagnitude, Trace, geo,
};
use qn_magnitude::wphase::{
    GreensProvider, NO_POLES_ZEROS, WChannel, WSkip, WSkipReason, WStage, WStation, WphaseConfig,
    WphaseFailReason, WphaseFailure, WphaseResult, invert_wphase_with, required_span,
};
use qn_magnitude::{ChannelResponse, MagnitudeDiagnostic};

/// Stations up to this far (degrees) give a fresh event its first Mww,
/// before the farther stations' windows are recorded: every window within
/// it ends about 21 minutes after the origin, and the Mww of those stations
/// alone is within a few hundredths of the full set's (the parity check of
/// `qn-engine/tests/wphase_parity.rs`).
pub const STAGED_MAX_DEG: f64 = 50.0;

/// The diagnostics' magnitude type.
const MWW: &str = "Mww";

/// The longest error text a diagnostic keeps.
const MAX_DETAIL: usize = 200;

/// What [`measure_wphase`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WphaseRun {
    /// Mww, with the stations used (their station magnitudes are Mww).
    pub magnitude: Option<Magnitude>,
    /// The moment tensor ([`WphaseResult::to_solution`]).
    pub solution: Option<CmtSolution>,
    /// Why there is no Mww.
    pub diagnostic: Option<MagnitudeDiagnostic>,
    /// The result came from the stations within [`STAGED_MAX_DEG`] (or
    /// those whose windows were recorded) because the farther stations'
    /// windows were not.
    pub staged: bool,
    /// When records that would change the result will exist (after `now`):
    /// for a staged result or a poor fit, the end of the latest window;
    /// for too few recorded windows, when enough are.
    pub rerun_at: Option<Epoch>,
}

/// A station the inversion may read: its input, distance (geocentric
/// degrees) and the end of the record its W window needs.
struct Candidate {
    station: WStation,
    delta: f64,
    needs_until: Epoch,
}

/// The preliminary magnitude the W-phase inversion starts from: Mwpd, else
/// Mwp, else 7.0.
pub fn preliminary_mw(magnitudes: &[Magnitude]) -> f64 {
    let find = |t: MagType| {
        magnitudes
            .iter()
            .find(|m| m.mag_type == t && m.value.is_finite())
            .map(|m| m.value)
    };
    find(MagType::Mwpd)
        .or_else(|| find(MagType::Mwp))
        .unwrap_or(7.0)
}

/// A channel the W phase may read: a vertical seismometer (instrument code
/// `H` or `L`).
fn vertical_seismometer(nslc: &Nslc) -> bool {
    matches!(nslc.cha.as_bytes(), [_, b'H' | b'L', b'Z'])
}

/// The seconds of `trace` inside `span`.
fn overlap(trace: &Trace, span: (Epoch, Epoch)) -> f64 {
    (trace.end().min(span.1) - trace.start.max(span.0)).max(0.0)
}

/// Each station of `stations` `cfg.distance_deg` from the epicentre with a
/// vertical seismometer record in `traces` and a P time: its earliest P
/// pick in `event`, else `tt`'s P. Per station one vertical (location and
/// channel): one with poles and zeros first, then the one whose record
/// covers most of its W span; of that channel the record covering most of
/// it. Stations without coordinates, out of range or without a P are left
/// out; so is an event without an origin.
fn candidates(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    tt: Option<&dyn TravelTimeModel>,
    cfg: &WphaseConfig,
) -> Vec<Candidate> {
    let Some(origin) = event.origin.as_ref() else {
        return Vec::new();
    };
    let hypo = origin.hypo;
    if !(hypo.time.is_finite() && hypo.lat.is_finite() && hypo.lon.is_finite()) {
        return Vec::new();
    }
    let mut picked: BTreeMap<StationId, Epoch> = BTreeMap::new();
    for p in event
        .picks
        .iter()
        .filter(|p| p.phase == Phase::P && p.time.is_finite())
    {
        let first = picked.entry(p.nslc.station_id()).or_insert(p.time);
        *first = first.min(p.time);
    }
    let src = Source {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: hypo.depth_km,
    };
    let mut by_station: BTreeMap<StationId, Vec<&Trace>> = BTreeMap::new();
    for t in traces.iter().filter(|t| vertical_seismometer(&t.nslc)) {
        by_station.entry(t.nslc.station_id()).or_default().push(t);
    }
    let mut out = Vec::new();
    for (id, records) in by_station {
        let Some(st) = stations
            .iter()
            .find(|s| s.id == id && s.lat.is_finite() && s.lon.is_finite())
        else {
            continue;
        };
        let (_, delta, _, _) = cfg.greens_key(&hypo, st.lat, st.lon);
        if !(delta >= cfg.distance_deg.0 && delta <= cfg.distance_deg.1) {
            continue;
        }
        let tp = picked.get(&id).copied().or_else(|| {
            let rcv = Receiver {
                id: id.to_string(),
                lat: st.lat,
                lon: st.lon,
                elev_km: st.elev_km(),
            };
            tt?.travel_time(Phase::P, &src, &rcv)
                .map(|t| hypo.time + t.time)
                .filter(|t| t.is_finite())
        });
        let Some(tp) = tp else {
            continue;
        };
        let span = required_span(tp, delta);
        let info = |t: &Trace| {
            st.channels
                .iter()
                .find(|c| c.loc == t.nslc.loc && c.cha == t.nslc.cha && c.active_at(hypo.time))
        };
        let best = records.iter().copied().max_by(|a, b| {
            let paz = |t: &Trace| info(t).is_some_and(|c| c.paz.is_some());
            (paz(a), overlap(a, span))
                .partial_cmp(&(paz(b), overlap(b, span)))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let Some(best) = best else {
            continue;
        };
        let channel = info(best);
        out.push(Candidate {
            station: WStation {
                station: id,
                lat: st.lat,
                lon: st.lon,
                tp: Some(tp),
                channels: vec![WChannel {
                    trace: best.clone(),
                    response: channel.and_then(ChannelResponse::from_channel),
                    azimuth_deg: channel.map_or(0.0, |c| c.azimuth),
                    dip_deg: channel.map_or(-90.0, |c| c.dip),
                }],
            },
            delta,
            needs_until: span.1,
        });
    }
    out
}

/// What a station left out of the inversion is counted as in
/// [`skip_summary`]: the responses without poles and zeros apart from the
/// missing ones, since the W phase reads only full responses.
fn skip_code(reason: &WSkipReason) -> &'static str {
    match reason {
        WSkipReason::NoResponse(text) if text == NO_POLES_ZEROS => "no_poles_zeros",
        WSkipReason::Gaps(_) => "gaps",
        other => other.code(),
    }
}

/// The stations `skipped` left out, by why, for a diagnostic's detail:
/// `code=count` joined with `;`, most stations first, then by code. Each
/// station counts once, by its first reason ([`skip_code`]). `None` when
/// none was left out.
fn skip_summary(skipped: &[WSkip]) -> Option<String> {
    let mut first: BTreeMap<&StationId, &'static str> = BTreeMap::new();
    for skip in skipped {
        first
            .entry(&skip.station)
            .or_insert_with(|| skip_code(&skip.reason));
    }
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for code in first.into_values() {
        *counts.entry(code).or_default() += 1;
    }
    let mut counts: Vec<(&'static str, usize)> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    (!counts.is_empty()).then(|| {
        counts
            .iter()
            .map(|(code, n)| format!("{code}={n}"))
            .collect::<Vec<_>>()
            .join(";")
    })
}

/// The diagnostic of `failure` at `now`: records too short becomes
/// `record_too_short` with when enough will exist (epoch seconds) while
/// that is still to come, else `too_few_stations` (the records that should
/// exist are missing). `too_few_stations` and `no_response` say, in their
/// detail, which stations were left out and why ([`skip_summary`]).
fn diagnostic(failure: &WphaseFailure, now: Epoch) -> MagnitudeDiagnostic {
    let diag =
        |reason: &str, detail: Option<String>, have: usize, need: usize| MagnitudeDiagnostic {
            mag_type: MWW.into(),
            reason: reason.into(),
            detail,
            n_valid: have,
            min_stations: need,
        };
    let skipped = || skip_summary(&failure.skipped);
    match &failure.reason {
        WphaseFailReason::TooFewStations { have, need } => {
            diag("too_few_stations", skipped(), *have, *need)
        }
        WphaseFailReason::NoResponse { have, need } => diag("no_response", skipped(), *have, *need),
        WphaseFailReason::RecordTooShort { have, need, until } if *until > now => diag(
            "record_too_short",
            Some(format!("{until:.0}")),
            *have,
            *need,
        ),
        WphaseFailReason::RecordTooShort { have, need, .. } => {
            diag("too_few_stations", skipped(), *have, *need)
        }
        WphaseFailReason::GreensFailed(e) => {
            let mut text = e.trim().to_string();
            if text.len() > MAX_DETAIL {
                let mut end = MAX_DETAIL;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
                text.push('…');
            }
            diag("greens_failed", Some(text), 0, 0)
        }
        WphaseFailReason::PoorFit { misfit } => {
            diag("poor_fit", Some(format!("{misfit:.2}")), 0, 0)
        }
    }
}

/// Mww of `r`: its value, every station fitted (used when one of its
/// channels was), each one's distance.
fn magnitude_of(r: &WphaseResult) -> Magnitude {
    let mut station_magnitudes: Vec<StationMagnitude> = Vec::new();
    for f in &r.fits {
        if let Some(sm) = station_magnitudes
            .iter_mut()
            .find(|sm| sm.station == f.station)
        {
            sm.used |= f.used;
            continue;
        }
        station_magnitudes.push(StationMagnitude {
            station: f.station.clone(),
            channel: f.channel.clone(),
            mag_type: MagType::Mww,
            value: r.mww,
            amplitude: f64::NAN,
            period: None,
            distance_km: f.distance_deg * geo::KM_PER_DEG,
            used: f.used,
        });
    }
    Magnitude {
        mag_type: MagType::Mww,
        value: r.mww,
        uncertainty: f64::NAN,
        station_magnitudes,
    }
}

/// Mww of `event` from the vertical records `traces` of `stations` (with
/// their responses), P from the picks or `tt`, starting from
/// [`preliminary_mw`] of `magnitudes`, Green's functions from `greens`
/// (`progress` told how many have come, as [`invert_wphase_with`] does).
///
/// When every station's W window ends by `now` the inversion uses them all.
/// Otherwise (a fresh event) it uses the stations within
/// [`STAGED_MAX_DEG`], or every station when fewer than the minimum are in
/// range there or have responses; a result is then
/// [`WphaseRun::staged`], and [`WphaseRun::rerun_at`] says when the full
/// set's records exist. Too few windows recorded yet says when there will
/// be enough (`record_too_short`); a poor fit says when the full set's
/// records exist.
///
/// No station with a vertical record in range: the `out_of_range`
/// diagnostic (detail `5°–90°`). No origin: nothing at all.
#[allow(clippy::too_many_arguments)]
pub fn measure_wphase(
    event: &Event,
    stations: &[Station],
    traces: &[Trace],
    tt: Option<&dyn TravelTimeModel>,
    magnitudes: &[Magnitude],
    greens: &dyn GreensProvider,
    cfg: &WphaseConfig,
    now: Epoch,
    progress: &(dyn Fn(WStage, usize, usize) + Sync),
) -> WphaseRun {
    let Some(origin) = event.origin.as_ref() else {
        return WphaseRun::default();
    };
    let hypo = origin.hypo;
    let all = candidates(event, stations, traces, tt, cfg);
    if all.is_empty() {
        return WphaseRun {
            diagnostic: Some(MagnitudeDiagnostic {
                mag_type: MWW.into(),
                reason: "out_of_range".into(),
                detail: Some(format!(
                    "{:.0}°–{:.0}°",
                    cfg.distance_deg.0, cfg.distance_deg.1
                )),
                n_valid: 0,
                min_stations: cfg.min_stations,
            }),
            ..WphaseRun::default()
        };
    }
    let prelim = preliminary_mw(magnitudes);
    let full_at = all
        .iter()
        .map(|c| c.needs_until)
        .fold(f64::NEG_INFINITY, f64::max);
    let fresh = full_at > now;
    let invert = |set: &[&Candidate]| {
        let input: Vec<WStation> = set.iter().map(|c| c.station.clone()).collect();
        invert_wphase_with(&input, &hypo, prelim, greens, cfg, progress)
    };
    let every: Vec<&Candidate> = all.iter().collect();
    let result = if fresh {
        let near: Vec<&Candidate> = all.iter().filter(|c| c.delta <= STAGED_MAX_DEG).collect();
        match invert(&near) {
            Err(WphaseFailure {
                reason:
                    WphaseFailReason::TooFewStations { .. } | WphaseFailReason::NoResponse { .. },
                ..
            }) => invert(&every),
            other => other,
        }
    } else {
        invert(&every)
    };
    match result {
        Ok(r) => WphaseRun {
            magnitude: Some(magnitude_of(&r)),
            solution: Some(r.to_solution()),
            diagnostic: None,
            staged: fresh,
            rerun_at: fresh.then_some(full_at),
        },
        Err(failure) => {
            let rerun_at = match failure.reason {
                WphaseFailReason::RecordTooShort { until, .. } if until > now => Some(until),
                WphaseFailReason::PoorFit { .. } if fresh => Some(full_at),
                _ => None,
            };
            WphaseRun {
                diagnostic: Some(diagnostic(&failure, now)),
                rerun_at,
                ..WphaseRun::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{ChannelInfo, Hypocenter, Origin, Pick, ResponseUnits};
    use qn_magnitude::wphase::testkit::{broadband_paz, ring_point, vertical_counts};
    use qn_magnitude::wphase::{GfKey, WGreens, geocentric_geometry};

    const T0: Epoch = 1_000_000.0;
    /// The P the tests pick at 45°, s after the origin.
    const TP_S: f64 = 480.0;

    /// Syngine's Green's functions at 45°, 30 km, every 2 s
    /// (`qn-magnitude/tests/fixtures/wphase/README.md`).
    fn fixture() -> WGreens {
        WGreens::from_bytes(include_bytes!(
            "../../qn-magnitude/tests/fixtures/wphase/gf_prem_a_10s_d30000_x4500_t2000.qngf"
        ))
        .unwrap()
    }

    /// Serves the fixture for its own key; keeps the keys it is asked.
    struct Fixed(WGreens, std::sync::Mutex<Vec<GfKey>>);

    impl GreensProvider for Fixed {
        fn greens(&self, key: &GfKey) -> Result<WGreens, String> {
            self.1.lock().unwrap().push(key.clone());
            if *key == self.0.key {
                Ok(self.0.clone())
            } else {
                Err(format!("HTTP 404: no {key:?}"))
            }
        }
    }

    fn provider() -> Fixed {
        Fixed(fixture(), std::sync::Mutex::new(Vec::new()))
    }

    fn cfg() -> WphaseConfig {
        WphaseConfig {
            gf_dt_s: 2.0,
            gf_length_s: 1300.0,
            ..WphaseConfig::default()
        }
    }

    fn event() -> Event {
        Event {
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: T0,
                    lat: 0.0,
                    lon: 0.0,
                    depth_km: 30.0,
                },
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// A thrust of M0 10²⁰ N·m (Mw 7.27), `[Mrr … Mtp]`.
    fn tensor() -> [f64; 6] {
        let plane = qn_core::FocalPlane {
            strike: 30.0,
            dip: 40.0,
            rake: 95.0,
        };
        qn_magnitude::wphase::ned_to_rtp(qn_magnitude::double_couple(plane, 1e20))
    }

    /// `n` stations `deg` from the source with an LHZ record from the
    /// origin for `secs` (the W phase of [`tensor`] where the fixture
    /// holds it, at 45°), a P pick `tp_s` after the origin, a broadband
    /// response; named `{prefix}{i}`.
    fn ring(
        prefix: &str,
        n: usize,
        deg: f64,
        tp_s: f64,
        secs: f64,
    ) -> (Vec<Station>, Vec<Trace>, Vec<Pick>) {
        let gf = fixture();
        let paz = broadband_paz();
        let (mut stations, mut traces, mut picks) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..n {
            let az = 15.0 + 360.0 * i as f64 / n as f64;
            let (lat, lon) = ring_point(deg, az);
            let (_, a, back_az) = geocentric_geometry(0.0, 0.0, lat, lon);
            let sta = format!("{prefix}{i}");
            let mut st = Station::new("XX", &sta, lat, lon, 0.0);
            st.channels.push(ChannelInfo {
                loc: "00".into(),
                cha: "LHZ".into(),
                rate: 1.0,
                azimuth: 0.0,
                dip: -90.0,
                sensitivity: Some(paz.sensitivity),
                units: ResponseUnits::Velocity,
                paz: Some(paz.clone()),
                ..Default::default()
            });
            stations.push(st);
            let x = vertical_counts(&gf, tensor(), 12.0, a, back_az, 1.0, secs, &paz, 1e-7);
            let nslc = Nslc::new("XX", &sta, "00", "LHZ");
            traces.push(Trace::new(nslc.clone(), T0, 1.0, x));
            picks.push(Pick::manual(nslc, Phase::P, T0 + tp_s));
        }
        (stations, traces, picks)
    }

    fn run(
        e: &Event,
        stations: &[Station],
        traces: &[Trace],
        greens: &dyn GreensProvider,
        now: Epoch,
    ) -> WphaseRun {
        measure_wphase(
            e,
            stations,
            traces,
            None,
            &[],
            greens,
            &cfg(),
            now,
            &|_, _, _| {},
        )
    }

    /// Mwpd, else Mwp, else 7.0.
    #[test]
    fn the_preliminary_magnitude() {
        let m = |t: MagType, v: f64| Magnitude {
            mag_type: t,
            value: v,
            uncertainty: f64::NAN,
            station_magnitudes: Vec::new(),
        };
        assert_eq!(preliminary_mw(&[]), 7.0);
        assert_eq!(preliminary_mw(&[m(MagType::Mwp, 6.6)]), 6.6);
        assert_eq!(
            preliminary_mw(&[m(MagType::Mwp, 6.6), m(MagType::Mwpd, 6.9)]),
            6.9
        );
        assert_eq!(
            preliminary_mw(&[m(MagType::Mwpd, f64::NAN), m(MagType::Mwp, 6.6)]),
            6.6
        );
    }

    /// Every window recorded: Mww from all stations at once, its station
    /// magnitudes the stations used, its solution the tensor; nothing to
    /// run again.
    #[test]
    fn a_recorded_event_uses_every_station() {
        let (stations, traces, picks) = ring("R", 8, 45.0, TP_S, 1298.0);
        let mut e = event();
        e.picks = picks;
        let gf = provider();
        let r = run(&e, &stations, &traces, &gf, T0 + 86_400.0);
        let m = r.magnitude.as_ref().expect("Mww");
        assert_eq!(m.mag_type, MagType::Mww);
        assert!((m.value - 7.27).abs() < 0.05, "{}", m.value);
        assert_eq!(m.n_used(), 8);
        assert!(m.station_magnitudes.iter().all(|s| s.channel == "LHZ"));
        assert!((m.station_magnitudes[0].distance_km / geo::KM_PER_DEG - 45.0).abs() < 0.01);
        let sol = r.solution.as_ref().expect("solution");
        assert_eq!(sol.mw, m.value);
        assert_eq!(sol.n_sta, 8);
        assert!(!r.staged && r.rerun_at.is_none() && r.diagnostic.is_none());
    }

    /// A fresh event: the 45° stations' windows are recorded, the 80°
    /// ones' are not. Mww from the near stations alone, staged, and run
    /// again when the far windows end (their P plus 15 s/° × 80° and the
    /// taper); the far stations' Green's functions are never asked for.
    #[test]
    fn a_fresh_event_measures_the_near_stations_first() {
        let (mut stations, mut traces, mut picks) = ring("N", 6, 45.0, TP_S, 1298.0);
        let far_tp = 700.0;
        let (s, t, p) = ring("F", 4, 80.0, far_tp, 1298.0);
        stations.extend(s);
        traces.extend(t);
        picks.extend(p);
        let mut e = event();
        e.picks = picks;
        let gf = provider();
        let now = T0 + 1400.0;
        let r = run(&e, &stations, &traces, &gf, now);
        let m = r.magnitude.as_ref().expect("staged Mww");
        assert_eq!(m.n_used(), 6);
        assert!(
            m.station_magnitudes
                .iter()
                .all(|s| s.station.sta.starts_with('N'))
        );
        assert!(r.staged);
        let far_end = T0 + far_tp + 15.0 * 80.0 + 60.0;
        let at = r.rerun_at.expect("a rerun");
        assert!(
            (at - far_end).abs() < 1.0,
            "{} vs {}",
            at - T0,
            far_end - T0
        );
        // The six near stations' one key at 45°, then the centroid-depth
        // search's seven other depths there; nothing at 80°.
        let asked = gf.1.lock().unwrap().clone();
        assert_eq!(asked.len(), 8, "{asked:?}");
        assert!(asked.iter().all(|k| k.distance_deg() == 45.0), "{asked:?}");
        // Once the far windows end it is no longer fresh: all stations are
        // read (the far records end before their windows do, so the near
        // ones measure again), and nothing more is due.
        let r = run(&e, &stations, &traces, &gf, at + 1.0);
        assert!(!r.staged && r.rerun_at.is_none());
        assert_eq!(r.magnitude.map(|m| m.n_used()), Some(6));
    }

    /// Too few windows recorded yet: `record_too_short`, with when there
    /// will be enough (epoch seconds), and a rerun then; once that time is
    /// past, the records that should exist are missing: too few stations.
    #[test]
    fn too_few_windows_say_when_there_will_be_enough() {
        let (stations, traces, picks) = ring("R", 6, 45.0, TP_S, 1000.0);
        let mut e = event();
        e.picks = picks;
        let gf = provider();
        let r = run(&e, &stations, &traces, &gf, T0 + 1000.0);
        let d = r.diagnostic.as_ref().expect("a diagnostic");
        assert_eq!(
            (d.mag_type.as_str(), d.reason.as_str()),
            ("Mww", "record_too_short")
        );
        let until = T0 + TP_S + 675.0 + 60.0;
        assert_eq!(d.detail.as_deref(), Some(format!("{until:.0}").as_str()));
        assert_eq!((d.n_valid, d.min_stations), (0, 5));
        assert_eq!(r.rerun_at, Some(until));
        assert!(r.magnitude.is_none());
        let r = run(&e, &stations, &traces, &gf, T0 + 86_400.0);
        let d = r.diagnostic.expect("a diagnostic");
        assert_eq!(d.reason, "too_few_stations");
        assert_eq!(d.detail.as_deref(), Some("record_too_short=6"));
        assert!(r.rerun_at.is_none());
    }

    /// Too few stations with poles and zeros (six of eight have only their
    /// sensitivity): `no_response`, its detail the stations left out and
    /// why. Too few stations left (four with gaps, one without any
    /// response): `too_few_stations`, most stations first.
    #[test]
    fn left_out_stations_are_counted_by_why() {
        let (mut stations, traces, picks) = ring("R", 8, 45.0, TP_S, 1298.0);
        let mut e = event();
        e.picks = picks;
        for st in &mut stations[..6] {
            st.channels[0].paz = None;
        }
        let r = run(&e, &stations, &traces, &provider(), T0 + 86_400.0);
        let d = r.diagnostic.expect("a diagnostic");
        assert_eq!(d.reason, "no_response");
        assert_eq!(d.detail.as_deref(), Some("no_poles_zeros=6"));
        assert_eq!((d.n_valid, d.min_stations), (2, 5));

        let (mut stations, mut traces, picks) = ring("R", 8, 45.0, TP_S, 1298.0);
        for t in &mut traces[..4] {
            t.data[700..710].fill(f32::NAN);
        }
        stations[4].channels[0].paz = None;
        stations[4].channels[0].sensitivity = None;
        e.picks = picks;
        let r = run(&e, &stations, &traces, &provider(), T0 + 86_400.0);
        let d = r.diagnostic.expect("a diagnostic");
        assert_eq!(d.reason, "too_few_stations");
        assert_eq!(d.detail.as_deref(), Some("gaps=4;no_response=1"));
        assert_eq!((d.n_valid, d.min_stations), (3, 5));
    }

    /// Green's functions unavailable (offline): `greens_failed` with the
    /// error; no station in range: `out_of_range`; no origin: nothing.
    #[test]
    fn failures_become_diagnostics() {
        struct Offline;
        impl GreensProvider for Offline {
            fn greens(&self, _: &GfKey) -> Result<WGreens, String> {
                Err("transport error: connection refused".into())
            }
        }
        let (stations, traces, picks) = ring("R", 6, 45.0, TP_S, 1298.0);
        let mut e = event();
        e.picks = picks;
        let r = run(&e, &stations, &traces, &Offline, T0 + 86_400.0);
        let d = r.diagnostic.expect("a diagnostic");
        assert_eq!(d.reason, "greens_failed");
        assert_eq!(
            d.detail.as_deref(),
            Some("transport error: connection refused")
        );
        assert!(r.rerun_at.is_none());
        let (near, near_traces, _) = ring("L", 6, 2.0, 30.0, 300.0);
        let r = run(&event(), &near, &near_traces, &provider(), T0 + 86_400.0);
        let d = r.diagnostic.expect("a diagnostic");
        assert_eq!(d.reason, "out_of_range");
        assert_eq!(d.detail.as_deref(), Some("5°–90°"));
        let r = run(&Event::default(), &stations, &traces, &provider(), T0);
        assert_eq!(r, WphaseRun::default());
    }
}
