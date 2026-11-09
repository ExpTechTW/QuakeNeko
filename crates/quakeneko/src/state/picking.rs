//! Pick edits and how picking input becomes them (pure).
//!
//! There is one picking state machine: qn-waveview's [`PickController`]
//! (`qn_waveview::PickController`), which the wave views run with
//! [`PickBindings`](qn_waveview::PickBindings) built from the app's key bindings. It reports
//! [`PickAction`]s whose targets are positions in the per-channel pick lists the view was
//! drawn with ([`channel_picks`]); [`edits_for_action`] turns them into [`PickEdit`]s, which
//! [`crate::state::AppState::edit`] applies with undo/redo.
//!
//! Picks are per station and phase (as HYPO71 wants them): a view shows a station's picks on
//! every one of its channels, and placing a phase the station already has replaces it
//! (keeping the polarity already read).
//!
//! Actions invoked without a pointer (command palette, menus, chords with modifiers) use
//! the same edits through [`manual_pick`] and [`key_target`].

use qn_core::{Epoch, Event, Nslc, Phase, Pick, PickSource, Polarity, StationId};
use qn_waveview::{PickAction, PickTarget};

/// A pick by identity: its station and phase.
pub type PickRef = (StationId, Phase);

/// One undoable change to the event's picks.
#[derive(Clone, Debug, PartialEq)]
pub enum PickEdit {
    /// Add a pick or replace the same station + phase.
    Upsert(Pick),
    /// Move the pick of `phase` on `sta` to `time` (it becomes a manual pick).
    Move {
        /// Station.
        sta: StationId,
        /// Phase.
        phase: Phase,
        /// New time.
        time: Epoch,
    },
    /// Set the timing uncertainty and the HYPO71 weight that goes with it.
    SetUncertainty {
        /// Station.
        sta: StationId,
        /// Phase.
        phase: Phase,
        /// Uncertainty, s.
        uncertainty: f64,
        /// Weight code derived from the uncertainty.
        weight: u8,
    },
    /// Remove the pick of `phase` on `sta`.
    Remove {
        /// Station.
        sta: StationId,
        /// Phase.
        phase: Phase,
    },
    /// Set the first-motion polarity.
    SetPolarity {
        /// Station.
        sta: StationId,
        /// Phase.
        phase: Phase,
        /// New polarity.
        polarity: Polarity,
    },
    /// Set the HYPO71 weight code.
    SetWeight {
        /// Station.
        sta: StationId,
        /// Phase.
        phase: Phase,
        /// Weight 0–4.
        weight: u8,
    },
    /// Remove every pick.
    ClearAll,
    /// Replace all automatic picks by these (manual picks on the same station and phase win).
    ReplaceAuto(Vec<Pick>),
}

impl PickEdit {
    /// Applies the edit; returns whether anything changed.
    pub fn apply(&self, event: &mut Event) -> bool {
        let before = event.picks.clone();
        match self {
            PickEdit::Upsert(p) => event.upsert_pick(p.clone()),
            PickEdit::Move { sta, phase, time } => {
                if let Some(p) = find_mut(event, sta, *phase)
                    && time.is_finite()
                {
                    p.time = *time;
                    p.source = PickSource::Manual;
                }
            }
            PickEdit::SetUncertainty {
                sta,
                phase,
                uncertainty,
                weight,
            } => {
                if let Some(p) = find_mut(event, sta, *phase)
                    && uncertainty.is_finite()
                {
                    p.uncertainty = uncertainty.max(0.0);
                    p.weight = (*weight).min(4);
                }
            }
            PickEdit::Remove { sta, phase } => {
                event.remove_pick(sta, *phase);
            }
            PickEdit::SetPolarity {
                sta,
                phase,
                polarity,
            } => {
                if let Some(p) = find_mut(event, sta, *phase) {
                    p.polarity = *polarity;
                }
            }
            PickEdit::SetWeight { sta, phase, weight } => {
                if let Some(p) = find_mut(event, sta, *phase) {
                    p.weight = (*weight).min(4);
                }
            }
            PickEdit::ClearAll => event.picks.clear(),
            PickEdit::ReplaceAuto(picks) => {
                event.picks.retain(|p| p.source == PickSource::Manual);
                for p in picks {
                    let sid = p.nslc.station_id();
                    let has_manual = event
                        .picks
                        .iter()
                        .any(|m| m.phase == p.phase && m.nslc.station_id() == sid);
                    if !has_manual {
                        event.picks.push(p.clone());
                    }
                }
            }
        }
        event.picks != before
    }
}

fn find_mut<'a>(event: &'a mut Event, sta: &StationId, phase: Phase) -> Option<&'a mut Pick> {
    event
        .picks
        .iter_mut()
        .find(|p| p.phase == phase && &p.nslc.station_id() == sta)
}

fn find<'a>(event: &'a Event, sta: &StationId, phase: Phase) -> Option<&'a Pick> {
    event
        .picks
        .iter()
        .find(|p| p.phase == phase && &p.nslc.station_id() == sta)
}

/// Settings manual picking needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickSettings {
    /// Uncertainty bounds for weight codes 0–3.
    pub weight_bounds: [f64; 4],
    /// Uncertainty of a manual pick, s.
    pub default_uncertainty: f64,
}

impl Default for PickSettings {
    fn default() -> Self {
        Self {
            weight_bounds: qn_core::pick::DEFAULT_WEIGHT_BOUNDS,
            default_uncertainty: 0.05,
        }
    }
}

/// The picks a view shows on each of its channels: every pick of the channel's station,
/// in event order. Pick targets reported by the view index into these lists.
pub fn channel_picks(channels: &[Nslc], picks: &[Pick]) -> Vec<Vec<Pick>> {
    channels
        .iter()
        .map(|c| {
            let sid = c.station_id();
            picks
                .iter()
                .filter(|p| p.nslc.station_id() == sid)
                .cloned()
                .collect()
        })
        .collect()
}

/// A manual pick on `nslc` at `time` with the configured uncertainty and matching weight;
/// re-picking a phase keeps the polarity already read for it.
pub fn manual_pick(
    nslc: &Nslc,
    phase: Phase,
    time: Epoch,
    settings: &PickSettings,
    event: &Event,
) -> Pick {
    let mut pick = Pick::manual(nslc.clone(), phase, time);
    pick.uncertainty = settings.default_uncertainty;
    pick.set_weight_from_uncertainty(&settings.weight_bounds);
    if let Some(old) = find(event, &nslc.station_id(), phase) {
        pick.polarity = old.polarity;
    }
    pick
}

/// The weight code an uncertainty maps to under `bounds`.
pub fn weight_for(uncertainty: f64, bounds: &[f64; 4]) -> u8 {
    let mut p = Pick::manual(Nslc::default(), Phase::P, 0.0);
    p.uncertainty = uncertainty;
    p.set_weight_from_uncertainty(bounds);
    p.weight
}

/// A polarity key toggles: asking for the polarity a pick already has clears it.
pub fn toggled_polarity(current: Option<Polarity>, wanted: Polarity) -> Polarity {
    if wanted != Polarity::Unknown && current == Some(wanted) {
        Polarity::Unknown
    } else {
        wanted
    }
}

/// What one picking action amounts to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionOutcome {
    /// Edits to apply (with undo).
    pub edits: Vec<PickEdit>,
    /// The selected pick changed (`Some(None)` = deselected).
    pub select: Option<Option<PickRef>>,
}

/// The identity of the pick a target points at.
pub fn target_ref(
    target: PickTarget,
    channels: &[Nslc],
    per_channel: &[Vec<Pick>],
) -> Option<PickRef> {
    let ch = channels.get(target.channel)?;
    let p = per_channel.get(target.channel)?.get(target.index)?;
    Some((ch.station_id(), p.phase))
}

/// Turns a view's picking action into edits. `channels` and `per_channel` must be the
/// slices the view was drawn with this frame.
pub fn edits_for_action(
    action: &PickAction,
    channels: &[Nslc],
    per_channel: &[Vec<Pick>],
    event: &Event,
    settings: &PickSettings,
) -> ActionOutcome {
    let mut out = ActionOutcome::default();
    let target = |t: &PickTarget| target_ref(*t, channels, per_channel);
    match action {
        PickAction::Place {
            channel,
            phase,
            time,
        } => {
            if let Some(nslc) = channels.get(*channel)
                && time.is_finite()
            {
                out.edits.push(PickEdit::Upsert(manual_pick(
                    nslc, *phase, *time, settings, event,
                )));
                out.select = Some(Some((nslc.station_id(), *phase)));
            }
        }
        PickAction::Move { target: t, time } => {
            if let Some((sta, phase)) = target(t) {
                out.edits.push(PickEdit::Move {
                    sta: sta.clone(),
                    phase,
                    time: *time,
                });
                out.select = Some(Some((sta, phase)));
            }
        }
        PickAction::SetUncertainty {
            target: t,
            uncertainty,
        } => {
            if let Some((sta, phase)) = target(t) {
                out.edits.push(PickEdit::SetUncertainty {
                    sta,
                    phase,
                    uncertainty: *uncertainty,
                    weight: weight_for(*uncertainty, &settings.weight_bounds),
                });
            }
        }
        PickAction::SetPolarity {
            target: t,
            polarity,
        } => {
            if let Some((sta, phase)) = target(t) {
                let current = find(event, &sta, phase).map(|p| p.polarity);
                out.edits.push(PickEdit::SetPolarity {
                    sta,
                    phase,
                    polarity: toggled_polarity(current, *polarity),
                });
            }
        }
        PickAction::SetWeight { target: t, weight } => {
            if let Some((sta, phase)) = target(t) {
                out.edits.push(PickEdit::SetWeight {
                    sta,
                    phase,
                    weight: (*weight).min(4),
                });
            }
        }
        PickAction::Delete { target: t } => {
            if let Some((sta, phase)) = target(t) {
                out.edits.push(PickEdit::Remove { sta, phase });
            }
        }
        PickAction::Select(t) => {
            out.select = Some(t.as_ref().and_then(target));
        }
    }
    out
}

/// The pick a pointer-less key command (palette, menu) acts on: the selected pick if it
/// still exists, else the pick nearest `cursor` on the hovered station.
pub fn key_target(
    selected: Option<&PickRef>,
    hover: Option<(&Nslc, Epoch)>,
    event: &Event,
) -> Option<PickRef> {
    if let Some((sta, phase)) = selected
        && find(event, sta, *phase).is_some()
    {
        return Some((sta.clone(), *phase));
    }
    let (nslc, t) = hover?;
    let sid = nslc.station_id();
    event
        .picks_for(&sid)
        .into_iter()
        .min_by(|a, b| (a.time - t).abs().total_cmp(&(b.time - t).abs()))
        .map(|p| (sid.clone(), p.phase))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z() -> Nslc {
        Nslc::new("TW", "HWA", "", "HHZ")
    }

    fn e() -> Nslc {
        Nslc::new("TW", "HWA", "", "HHE")
    }

    fn apply_all(event: &mut Event, out: &ActionOutcome) {
        for e in &out.edits {
            e.apply(event);
        }
    }

    #[test]
    fn station_picks_show_on_every_component() {
        let mut ev = Event::default();
        ev.upsert_pick(Pick::manual(z(), Phase::P, 10.0));
        ev.upsert_pick(Pick::manual(
            Nslc::new("TW", "TTN", "", "HHZ"),
            Phase::P,
            12.0,
        ));
        let lists = channel_picks(&[z(), e(), Nslc::new("TW", "NCU", "", "HHZ")], &ev.picks);
        assert_eq!(lists[0].len(), 1);
        assert_eq!(lists[1].len(), 1, "the HHE band shows the station's P");
        assert!(lists[2].is_empty());
    }

    #[test]
    fn place_move_uncertainty_polarity_weight_delete() {
        let s = PickSettings::default();
        let chans = [z(), e()];
        let mut ev = Event::default();
        let place = PickAction::Place {
            channel: 1,
            phase: Phase::S,
            time: 20.0,
        };
        let out = edits_for_action(&place, &chans, &channel_picks(&chans, &ev.picks), &ev, &s);
        assert_eq!(out.select, Some(Some((z().station_id(), Phase::S))));
        apply_all(&mut ev, &out);
        assert_eq!(ev.picks.len(), 1);
        assert_eq!(
            ev.picks[0].nslc,
            e(),
            "placed on the channel under the pointer"
        );
        assert_eq!(ev.picks[0].weight, 0); // 0.05 s ≤ first bound

        let t = PickTarget {
            channel: 0,
            index: 0,
        };
        let lists = channel_picks(&chans, &ev.picks);
        let out = edits_for_action(
            &PickAction::Move {
                target: t,
                time: 21.0,
            },
            &chans,
            &lists,
            &ev,
            &s,
        );
        apply_all(&mut ev, &out);
        assert_eq!(ev.picks[0].time, 21.0);

        let lists = channel_picks(&chans, &ev.picks);
        let out = edits_for_action(
            &PickAction::SetUncertainty {
                target: t,
                uncertainty: 0.6,
            },
            &chans,
            &lists,
            &ev,
            &s,
        );
        apply_all(&mut ev, &out);
        assert_eq!(ev.picks[0].uncertainty, 0.6);
        assert_eq!(ev.picks[0].weight, weight_for(0.6, &s.weight_bounds));
        assert!(ev.picks[0].weight > 0);

        for (wanted, expect) in [
            (Polarity::Up, Polarity::Up),
            (Polarity::Up, Polarity::Unknown), // toggles back
            (Polarity::Down, Polarity::Down),
            (Polarity::Unknown, Polarity::Unknown),
        ] {
            let lists = channel_picks(&chans, &ev.picks);
            let out = edits_for_action(
                &PickAction::SetPolarity {
                    target: t,
                    polarity: wanted,
                },
                &chans,
                &lists,
                &ev,
                &s,
            );
            apply_all(&mut ev, &out);
            assert_eq!(ev.picks[0].polarity, expect);
        }
        let lists = channel_picks(&chans, &ev.picks);
        let out = edits_for_action(
            &PickAction::SetWeight {
                target: t,
                weight: 9,
            },
            &chans,
            &lists,
            &ev,
            &s,
        );
        apply_all(&mut ev, &out);
        assert_eq!(ev.picks[0].weight, 4);

        // Re-placing keeps the polarity read before.
        ev.picks[0].polarity = Polarity::Down;
        let lists = channel_picks(&chans, &ev.picks);
        let out = edits_for_action(
            &PickAction::Place {
                channel: 0,
                phase: Phase::S,
                time: 22.0,
            },
            &chans,
            &lists,
            &ev,
            &s,
        );
        apply_all(&mut ev, &out);
        assert_eq!(ev.picks.len(), 1);
        assert_eq!(ev.picks[0].polarity, Polarity::Down);

        let lists = channel_picks(&chans, &ev.picks);
        let out = edits_for_action(&PickAction::Delete { target: t }, &chans, &lists, &ev, &s);
        apply_all(&mut ev, &out);
        assert!(ev.picks.is_empty());
    }

    #[test]
    fn moving_an_automatic_pick_makes_it_manual() {
        let mut ev = Event::default();
        let mut p = Pick::manual(z(), Phase::P, 10.0);
        p.source = PickSource::StaLta;
        ev.picks.push(p);
        assert!(
            PickEdit::Move {
                sta: z().station_id(),
                phase: Phase::P,
                time: 10.2
            }
            .apply(&mut ev)
        );
        assert_eq!(ev.picks[0].source, PickSource::Manual);
        assert!(
            !PickEdit::Move {
                sta: z().station_id(),
                phase: Phase::S,
                time: 1.0
            }
            .apply(&mut ev),
            "no S pick: nothing changes"
        );
    }

    #[test]
    fn stale_targets_and_selection() {
        let s = PickSettings::default();
        let ev = Event::default();
        let out = edits_for_action(
            &PickAction::Delete {
                target: PickTarget {
                    channel: 3,
                    index: 0,
                },
            },
            &[z()],
            &[vec![]],
            &ev,
            &s,
        );
        assert!(out.edits.is_empty());
        let out = edits_for_action(&PickAction::Select(None), &[z()], &[vec![]], &ev, &s);
        assert_eq!(out.select, Some(None));
        let out = edits_for_action(
            &PickAction::Place {
                channel: 0,
                phase: Phase::P,
                time: f64::NAN,
            },
            &[z()],
            &[vec![]],
            &ev,
            &s,
        );
        assert!(out.edits.is_empty());
    }

    #[test]
    fn key_target_prefers_selection_then_nearest() {
        let mut ev = Event::default();
        ev.upsert_pick(Pick::manual(z(), Phase::P, 10.0));
        ev.upsert_pick(Pick::manual(z(), Phase::S, 20.0));
        let sel = (z().station_id(), Phase::S);
        assert_eq!(
            key_target(Some(&sel), Some((&z(), 10.1)), &ev),
            Some(sel.clone())
        );
        assert_eq!(
            key_target(None, Some((&e(), 11.0)), &ev),
            Some((z().station_id(), Phase::P))
        );
        let gone = (StationId::new("TW", "X"), Phase::P);
        assert_eq!(key_target(Some(&gone), None, &ev), None);
        assert_eq!(key_target(None, None, &ev), None);
    }

    #[test]
    fn weight_from_configured_uncertainty() {
        let s = PickSettings {
            weight_bounds: [0.01, 0.02, 0.03, 0.04],
            default_uncertainty: 0.035,
        };
        let p = manual_pick(&z(), Phase::S, 5.0, &s, &Event::default());
        assert_eq!(p.weight, 3);
        assert_eq!(p.uncertainty, 0.035);
        assert_eq!(p.source, PickSource::Manual);
        assert_eq!(weight_for(0.5, &s.weight_bounds), 4);
    }

    #[test]
    fn replace_auto_keeps_manual_picks() {
        let mut ev = Event::default();
        ev.upsert_pick(Pick::manual(z(), Phase::P, 10.0));
        let mut auto_p = Pick::manual(z(), Phase::P, 10.2);
        auto_p.source = PickSource::StaLta;
        let mut auto_s = Pick::manual(e(), Phase::S, 15.0);
        auto_s.source = PickSource::StaLta;
        let mut other = Pick::manual(Nslc::new("TW", "TTN", "", "HHZ"), Phase::P, 12.0);
        other.source = PickSource::Ml("PhaseNet ETHZ".into());
        assert!(PickEdit::ReplaceAuto(vec![auto_p, auto_s.clone(), other]).apply(&mut ev));
        assert_eq!(ev.picks.len(), 3);
        assert_eq!(
            ev.picks
                .iter()
                .find(|p| p.phase == Phase::P && p.nslc.sta == "HWA")
                .unwrap()
                .time,
            10.0
        );
        // A second run replaces the previous automatic picks.
        assert!(PickEdit::ReplaceAuto(vec![]).apply(&mut ev));
        assert_eq!(ev.picks.len(), 1);
        assert!(!PickEdit::ReplaceAuto(vec![]).apply(&mut ev));
        assert!(PickEdit::ClearAll.apply(&mut ev));
        assert!(!PickEdit::ClearAll.apply(&mut ev));
        assert!(
            !PickEdit::Remove {
                sta: StationId::new("TW", "X"),
                phase: Phase::P
            }
            .apply(&mut ev)
        );
    }
}
