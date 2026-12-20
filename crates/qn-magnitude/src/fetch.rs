//! The record a fetch asks for at a distant station: how much each scale
//! needs before P ([`record_need`]) and the span that covers them all with
//! a margin ([`fetch_span`]). Every fetch planner (a review or history
//! desk's teleseismic spans, 加入全球測站, a streaming session's archive)
//! asks for [`fetch_span`]; the measurements check a record against the
//! least each needs ([`crate::required_span`],
//! [`crate::wphase::required_span`]).
//!
//! **What each scale needs before P** (P the pick, else the model's time):
//!
//! - the body waves (mb, mB_BB, Mwp, Mwpd): the shortest noise window,
//!   from [`NOISE_FROM_S`] before P, plus the scale's taper;
//! - the surface waves (Ms_20, Ms_BB): a noise window as long as the signal
//!   window, ending [`NOISE_TO_S`] before P (before the origin without a P
//!   time), plus the taper — the window their noise gate compares with
//!   (see [`crate::teleseismic`], "Why as long"). S is not known when a
//!   fetch is planned, so the signal window opens at the fast group
//!   velocity: never shorter than the one measured. A record that lacks
//!   it (a live buffer) is still read, against as long a stretch of the
//!   signal as its noise window holds;
//! - the W phase (Mww): [`W_LEAD_S`].
//!
//! **The margin.** The fetch starts [`FETCH_MARGIN_S`] before the earliest
//! of those, so that a relocation or a pick edit that moves P up to that
//! much earlier keeps every station's record long enough: Mww refuses a
//! record that starts more than one sample after P − [`W_LEAD_S`], and an
//! origin 0.3 s earlier left 26 of an event's global stations without it
//! when their records began exactly there. The start is never more than
//! [`FETCH_MAX_BEFORE_P_S`] before P: the surface waves' noise window
//! reaches that far beyond about 112°, where the measurement reads the
//! shorter noise window the record holds.
//!
//! [`NOISE_FROM_S`]: crate::teleseismic::NOISE_FROM_S
//! [`NOISE_TO_S`]: crate::teleseismic::NOISE_TO_S
//! [`W_LEAD_S`]: crate::wphase::W_LEAD_S
//!
//! The end is the latest a scale needs: the signal window plus its taper,
//! capped at [`SPAN_MAX_AFTER_ORIGIN_S`] after the origin.

use qn_core::{Epoch, Hypocenter};

use crate::config::MagnitudeConfig;
use crate::teleseismic::{SPAN_MAX_AFTER_ORIGIN_S, TeleScale, planned_windows};
use crate::wphase;

/// A fetch starts this long before the earliest start any scale needs, s:
/// room for P to move earlier after the fetch.
pub const FETCH_MARGIN_S: f64 = 60.0;

/// … but never more than this long before P, s.
pub const FETCH_MAX_BEFORE_P_S: f64 = 2400.0;

/// A scale whose record a fetch plans for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchScale {
    /// One of the teleseismic scales ([`crate::teleseismic`]).
    Tele(TeleScale),
    /// The W phase ([`crate::wphase`]): Mww.
    W,
}

/// What a scale needs of a station's record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecordNeed {
    /// How long before P the record must start, s: before the P time used,
    /// or before the origin when there is none (the surface waves alone).
    pub before_p: f64,
    /// The epoch the record must reach.
    pub until: Epoch,
}

/// How much record `scale` needs at a station `delta_deg` (`delta_km`) from
/// `hypo`, P at `tp` (its pick, else the model's): see the module
/// documentation. The teleseismic scales follow `cfg`; `None` when the scale
/// does not measure the station (not configured, out of its distance
/// range, the focus too deep, no P time for the body waves) or the inputs
/// are not finite. For [`FetchScale::W`] the caller decides whether the W
/// phase measures the station and passes its W-phase distance as
/// `delta_deg`; it needs a P time.
pub fn record_need(
    scale: FetchScale,
    hypo: &Hypocenter,
    delta_deg: f64,
    delta_km: f64,
    tp: Option<Epoch>,
    cfg: &MagnitudeConfig,
) -> Option<RecordNeed> {
    if !(hypo.time.is_finite() && delta_deg.is_finite() && delta_km.is_finite()) {
        return None;
    }
    let tp = tp.filter(|t| t.is_finite());
    match scale {
        FetchScale::W => {
            let tp = tp?;
            let (from, until) = wphase::required_span(tp, delta_deg);
            Some(RecordNeed {
                before_p: tp - from,
                until,
            })
        }
        FetchScale::Tele(scale) => {
            let (c, signal, noise) = planned_windows(scale, hypo, delta_deg, delta_km, tp, cfg)?;
            let noise_len = if scale.is_surface_wave() {
                (signal.1 - signal.0).max(noise.1 - noise.0)
            } else {
                noise.1 - noise.0
            };
            let p_ref = tp.unwrap_or(hypo.time);
            Some(RecordNeed {
                before_p: p_ref - (noise.1 - noise_len - c.taper_s),
                until: signal.1 + c.taper_s,
            })
        }
    }
}

/// The record `(from, to)` (epochs) a fetch asks for at a station
/// `delta_deg` (`delta_km`) from `hypo`, P at `tp` (its pick, else the
/// model's): every teleseismic scale `cfg` measures there and, when
/// `w_delta` is the station's W-phase distance (the caller's choice: a
/// review desk, the station in the W distance range), the W phase
/// ([`record_need`]). It starts [`FETCH_MARGIN_S`] before the earliest
/// start they need, at most [`FETCH_MAX_BEFORE_P_S`] before P (the origin
/// without a P time), and ends at the latest end, capped at
/// [`SPAN_MAX_AFTER_ORIGIN_S`] after the origin. It always holds
/// [`crate::required_span`]. `None` when no scale measures the station.
pub fn fetch_span(
    hypo: &Hypocenter,
    delta_deg: f64,
    delta_km: f64,
    tp: Option<Epoch>,
    cfg: &MagnitudeConfig,
    w_delta: Option<f64>,
) -> Option<(Epoch, Epoch)> {
    let tp = tp.filter(|t| t.is_finite());
    let (before_p, until) = TeleScale::ALL
        .into_iter()
        .filter_map(|scale| {
            record_need(FetchScale::Tele(scale), hypo, delta_deg, delta_km, tp, cfg)
        })
        .chain(w_delta.and_then(|d| record_need(FetchScale::W, hypo, d, delta_km, tp, cfg)))
        .map(|need| (need.before_p, need.until))
        .reduce(|(a, b), (c, d)| (a.max(c), b.max(d)))?;
    let p_ref = tp.unwrap_or(hypo.time);
    let from = p_ref - (before_p + FETCH_MARGIN_S).min(FETCH_MAX_BEFORE_P_S);
    let to = until.min(hypo.time + SPAN_MAX_AFTER_ORIGIN_S);
    (to > from).then_some((from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::required_span;
    use crate::teleseismic::{
        NOISE_FROM_S, NOISE_TO_S, SURFACE_FAST_KM_S, SURFACE_SLOW_KM_S, SURFACE_TAIL_S,
    };
    use crate::wphase::W_LEAD_S;
    use qn_core::geo;

    const T0: Epoch = 1_700_000_000.0;

    fn hypo(depth_km: f64) -> Hypocenter {
        Hypocenter {
            time: T0,
            lat: 0.0,
            lon: 0.0,
            depth_km,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// The surface waves' planned signal window length at `km`.
    fn surface_len(km: f64) -> f64 {
        km / SURFACE_SLOW_KM_S + SURFACE_TAIL_S - km / SURFACE_FAST_KM_S
    }

    #[test]
    fn each_scale_needs_its_noise_window_and_taper_before_p() {
        let cfg = MagnitudeConfig::default();
        let (deg, tp) = (30.0, T0 + 370.0);
        let km = deg * geo::KM_PER_DEG;
        let need = |scale| record_need(scale, &hypo(10.0), deg, km, Some(tp), &cfg).unwrap();
        // Body waves: the shortest noise window plus the taper.
        for (scale, taper) in [
            (TeleScale::Mb, 10.0),
            (TeleScale::MbBb, 10.0),
            (TeleScale::Mwp, 20.0),
            (TeleScale::Mwpd, 20.0),
        ] {
            let n = need(FetchScale::Tele(scale));
            assert!(close(n.before_p, NOISE_FROM_S + taper), "{scale:?} {n:?}");
        }
        // Surface waves: a noise window as long as the signal window.
        let len = surface_len(km);
        assert!(len > NOISE_FROM_S - NOISE_TO_S);
        for scale in [TeleScale::Ms20, TeleScale::MsBb] {
            let n = need(FetchScale::Tele(scale));
            assert!(
                close(n.before_p, NOISE_TO_S + len + 60.0),
                "{scale:?} {n:?}"
            );
            assert!(close(
                n.until,
                T0 + km / SURFACE_SLOW_KM_S + SURFACE_TAIL_S + 60.0
            ));
        }
        // The W phase: 300 s before P to the window's end plus its taper.
        let w = need(FetchScale::W);
        assert!(close(w.before_p, W_LEAD_S));
        assert!(close(w.until, wphase::required_span(tp, deg).1));
    }

    #[test]
    fn scales_that_do_not_measure_need_nothing() {
        let cfg = MagnitudeConfig::default();
        let km = |deg: f64| deg * geo::KM_PER_DEG;
        let tele = |scale, depth, deg, tp| {
            record_need(
                FetchScale::Tele(scale),
                &hypo(depth),
                deg,
                km(deg),
                tp,
                &cfg,
            )
        };
        // Too deep for the surface waves; nearer than mb's 20°; beyond
        // Mwpd's 90°; no P time for a body wave; the W phase without P.
        assert!(tele(TeleScale::Ms20, 100.0, 30.0, Some(T0 + 370.0)).is_none());
        assert!(tele(TeleScale::Mb, 10.0, 10.0, Some(T0 + 140.0)).is_none());
        assert!(tele(TeleScale::Mwpd, 10.0, 95.0, Some(T0 + 800.0)).is_none());
        assert!(tele(TeleScale::Mb, 10.0, 30.0, None).is_none());
        assert!(tele(TeleScale::Ms20, 10.0, f64::NAN, None).is_none());
        let w = |tp| record_need(FetchScale::W, &hypo(10.0), 30.0, km(30.0), tp, &cfg);
        assert!(w(None).is_none());
        assert!(w(Some(f64::NAN)).is_none());
        // The surface waves without P: before the origin.
        let n = tele(TeleScale::Ms20, 10.0, 30.0, None).unwrap();
        assert!(close(n.before_p, NOISE_TO_S + surface_len(km(30.0)) + 60.0));
    }

    #[test]
    fn the_fetch_starts_a_margin_before_the_earliest_need() {
        let cfg = MagnitudeConfig::default();
        let km = |deg: f64| deg * geo::KM_PER_DEG;
        // A deep focus: body waves and the W phase only; W's 300 s lead.
        let (deg, tp) = (30.0, T0 + 360.0);
        let deep = hypo(100.0);
        let (from, to) = fetch_span(&deep, deg, km(deg), Some(tp), &cfg, Some(deg)).unwrap();
        assert!(close(from, tp - W_LEAD_S - FETCH_MARGIN_S));
        assert!(close(to, wphase::required_span(tp, deg).1));
        // Without the W phase: mB_BB's end, and the body waves' start.
        let (from, to) = fetch_span(&deep, deg, km(deg), Some(tp), &cfg, None).unwrap();
        assert!(close(from, tp - (NOISE_FROM_S + 20.0) - FETCH_MARGIN_S));
        assert!(close(
            to,
            required_span(&deep, deg, km(deg), Some(tp), &cfg)
                .unwrap()
                .1
        ));
        // Shallow: the surface waves' noise window reaches farthest back.
        let shallow = hypo(10.0);
        let (from, to) = fetch_span(&shallow, deg, km(deg), Some(tp), &cfg, Some(deg)).unwrap();
        let lead = NOISE_TO_S + surface_len(km(deg)) + 60.0;
        assert!(lead > W_LEAD_S);
        assert!(close(from, tp - lead - FETCH_MARGIN_S));
        assert!(close(
            to,
            T0 + km(deg) / SURFACE_SLOW_KM_S + SURFACE_TAIL_S + 60.0
        ));
        // Ms_BB at 2°: the surface waves alone, a short window.
        let (from, _) = fetch_span(&shallow, 2.0, km(2.0), Some(T0 + 30.0), &cfg, None).unwrap();
        let lead = NOISE_TO_S + surface_len(km(2.0)) + 60.0;
        assert!(close(from, T0 + 30.0 - lead - FETCH_MARGIN_S));
        // Nothing measures a station 1° away.
        assert!(fetch_span(&shallow, 1.0, km(1.0), Some(T0 + 15.0), &cfg, None).is_none());
    }

    #[test]
    fn the_fetch_reaches_at_most_its_cap_before_p() {
        let cfg = MagnitudeConfig::default();
        let shallow = hypo(10.0);
        // The surface waves' window at 150° is longer than the cap.
        let (deg, tp) = (150.0, T0 + 1200.0);
        let km = deg * geo::KM_PER_DEG;
        assert!(NOISE_TO_S + surface_len(km) + 60.0 + FETCH_MARGIN_S > FETCH_MAX_BEFORE_P_S);
        let (from, to) = fetch_span(&shallow, deg, km, Some(tp), &cfg, None).unwrap();
        assert!(close(from, tp - FETCH_MAX_BEFORE_P_S));
        assert!(close(
            to,
            T0 + km / SURFACE_SLOW_KM_S + SURFACE_TAIL_S + 60.0
        ));
        // Below it at about 110°, capped beyond about 113°.
        let lead = |deg: f64| {
            let km = deg * geo::KM_PER_DEG;
            let (from, _) = fetch_span(&shallow, deg, km, None, &cfg, None).unwrap();
            T0 - from
        };
        assert!(lead(110.0) < FETCH_MAX_BEFORE_P_S);
        assert!(close(lead(113.0), FETCH_MAX_BEFORE_P_S));
    }

    #[test]
    fn the_fetch_holds_what_the_measurements_check() {
        let cfg = MagnitudeConfig::default();
        for depth in [10.0, 100.0] {
            for deg in [2.0, 5.0, 20.0, 45.0, 90.0, 100.0, 130.0, 160.0] {
                let km = deg * geo::KM_PER_DEG;
                let tp = T0 + 60.0 + 8.0 * deg;
                let Some(least) = required_span(&hypo(depth), deg, km, Some(tp), &cfg) else {
                    assert!(fetch_span(&hypo(depth), deg, km, Some(tp), &cfg, None).is_none());
                    continue;
                };
                let w = (5.0..=90.0).contains(&deg).then_some(deg);
                let (from, to) = fetch_span(&hypo(depth), deg, km, Some(tp), &cfg, w).unwrap();
                assert!(
                    from <= least.0 - FETCH_MARGIN_S && to >= least.1,
                    "{depth} {deg}"
                );
                if let Some(w) = w {
                    let (w0, w1) = wphase::required_span(tp, w);
                    assert!(from <= w0 - FETCH_MARGIN_S && to >= w1, "{depth} {deg}");
                }
            }
        }
    }

    /// An origin moved up to the margin earlier still finds its record:
    /// each scale's need for the new P lies inside the old fetch.
    #[test]
    fn a_p_up_to_the_margin_earlier_keeps_its_record() {
        let cfg = MagnitudeConfig::default();
        let (deg, tp) = (45.0, T0 + 480.0);
        let km = deg * geo::KM_PER_DEG;
        let (from, _) = fetch_span(&hypo(10.0), deg, km, Some(tp), &cfg, Some(deg)).unwrap();
        for shift in [0.3, 30.0, FETCH_MARGIN_S] {
            let mut moved = hypo(10.0);
            moved.time -= shift;
            let tp = tp - shift;
            let scales = TeleScale::ALL.into_iter().map(FetchScale::Tele);
            for scale in scales.chain([FetchScale::W]) {
                let need = record_need(scale, &moved, deg, km, Some(tp), &cfg).unwrap();
                assert!(tp - need.before_p >= from - 1e-6, "{scale:?} {shift}");
            }
        }
    }
}
